//! VYNX Studio — Slint GUI for VYNX (release 0.4.1).
//!
//! Nine views (chat, team, diagnostics, models & roles, history, trust,
//! token usage, access check, switch project) run through the shared
//! [`vynx_app::Controller`]. All domain logic lives in [`state`] and is tested
//! without a window; this module only wires Slint properties and callbacks to
//! the view model and background [`bridge`].
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use vynx_app::{AppEvent, Command, ControllerContext};
use vynx_core::{AccessMode, ProviderId};

use crate::bridge::{BridgeSender, StudioBridge};
use crate::state::{ChatLine, MENU_LABELS, StudioViewState};

slint::include_modules!();

pub mod bridge;
pub mod state;

thread_local! {
    /// State lives strictly on the Slint UI thread; background threads access it
    /// only through closures queued onto the main event loop.
    static UI_STATE: RefCell<Option<Rc<RefCell<StudioViewState>>>> = const { RefCell::new(None) };
    /// Cloneable command sender for closures queued onto the UI thread.
    static BRIDGE_SENDER: RefCell<Option<BridgeSender>> = const { RefCell::new(None) };
}

fn send_from_ui(command: Command) -> bool {
    BRIDGE_SENDER.with(|slot| slot.borrow().as_ref().is_some_and(|s| s.send(command)))
}

fn set_ui_state(state: StudioViewState) -> Rc<RefCell<StudioViewState>> {
    let rc = Rc::new(RefCell::new(state));
    UI_STATE.with(|slot| *slot.borrow_mut() = Some(Rc::clone(&rc)));
    rc
}

fn with_ui_state<R>(f: impl FnOnce(&mut StudioViewState) -> R) -> Option<R> {
    UI_STATE.with(|slot| {
        let rc = slot.borrow().as_ref().cloned()?;
        let result = f(&mut rc.borrow_mut());
        Some(result)
    })
}

fn color(rgb: (u8, u8, u8)) -> slint::Color {
    slint::Color::from_rgb_u8(rgb.0, rgb.1, rgb.2)
}

fn send_command(sender: &Option<BridgeSender>, command: Command) -> bool {
    sender.as_ref().is_some_and(|s| s.send(command))
}

fn set_status(message: String) {
    let _ = with_ui_state(|st| st.status_text = message);
}

fn messages(lines: &[ChatLine]) -> ModelRc<Message> {
    ModelRc::new(VecModel::from(
        lines
            .iter()
            .map(|line| Message {
                title: line.title.as_str().into(),
                body: line.body.as_str().into(),
                meta: line.meta.as_str().into(),
                from_user: line.from_user,
            })
            .collect::<Vec<_>>(),
    ))
}

fn sync_search(window: &MainWindow, state: &StudioViewState) {
    let query = window.get_search_text().trim().to_lowercase();
    let mut results = Vec::new();
    if !query.is_empty() {
        let mut add = |title: &str, tab: usize, index: Option<usize>| {
            if title.to_lowercase().contains(&query) {
                results.push(SearchResult {
                    title: title.into(),
                    tab: tab as i32,
                    index: index.map_or(-1, |i| i as i32),
                });
            }
        };
        for (i, title) in MENU_LABELS.iter().enumerate() {
            if state.is_tab_enabled(i) {
                add(title, i, None);
            }
        }
        for (i, agent) in state.agents.iter().enumerate() {
            add(&agent.title, state::TAB_CHAT, Some(i));
        }
        if state.studio_profile.modules.task_history {
            for (i, run) in state.history.iter().enumerate() {
                add(&run.task, state::TAB_HISTORY, Some(i));
            }
        }
    }
    window.set_results(ModelRc::new(VecModel::from(results)));
}

/// Sync read-only (`in`) Slint properties from the view model.
///
/// Editable `in-out` fields (`prompt-text`, `team-task`, `model-*`) are not
/// overwritten on every event so background probe/progress updates never clobber
/// user input. They are updated in [`sync_editors`] and in individual callbacks
/// after a successful submission.
fn sync_window(window: &MainWindow, state: &StudioViewState) {
    let badge = state.trust_badge();
    window.set_app_version(SharedString::from(vynx_core::VYNX_VERSION));
    window.set_light_theme(state.studio_profile.theme.is_light());
    window.set_mod_code_editor(state.studio_profile.modules.code_editor);
    window.set_mod_agent_team(state.studio_profile.modules.agent_team);
    window.set_mod_task_history(state.studio_profile.modules.task_history);
    window.set_mod_token_usage(state.studio_profile.modules.token_usage);
    window.set_mod_access_check(state.studio_profile.modules.access_check);
    window.set_mod_details_pane(state.studio_profile.modules.details_pane);
    window.set_active_preset(SharedString::from(
        state.studio_profile.active_preset_label(),
    ));
    window.set_project_path(SharedString::from(state.project.display().to_string()));
    window.set_project_name(SharedString::from(state.project_name.clone()));
    window.set_trust_label(SharedString::from(badge.label));
    window.set_trust_color(color(badge.rgb));
    window.set_trust_detail(SharedString::from(badge.detail));
    window.set_trust_can_grant(badge.can_grant);
    window.set_trust_can_revoke(badge.can_revoke);
    window.set_status_text(SharedString::from(state.status_text.clone()));
    window.set_active_run_label(SharedString::from(state.active_run_label.clone()));
    window.set_busy(state.busy);
    window.set_installing(state.installing());
    window.set_missing(state.agents.iter().any(|a| !a.available && !a.checking));
    window.set_messages(messages(&state.chat_lines));
    window.set_team_messages(messages(&state.team_lines));
    window.set_team_running(state.active_purpose == Some(vynx_app::RunPurpose::Team));
    window.set_activity(ModelRc::new(VecModel::from(
        state
            .activity
            .iter()
            .rev()
            .map(|s| SharedString::from(s.as_str()))
            .collect::<Vec<_>>(),
    )));
    sync_search(window, state);
    window.set_history_detail(SharedString::from(state.history_detail_text()));
    window.set_access_result(SharedString::from(state.access_result.clone()));
    window.set_merge_label(SharedString::from(state.merge.label()));
    window.set_default_access_label(SharedString::from(state.selected_default_access().label()));
    window.set_default_access_index(
        AccessMode::ALL
            .iter()
            .position(|m| *m == state.selected_default_access())
            .unwrap_or(0) as i32,
    );
    window.set_jobs_label(SharedString::from(state.jobs.to_string()));
    window.set_dirty_config(state.dirty_config);
    window.set_show_only_installed(state.show_only_installed);
    window.set_update_banner(SharedString::from(state.update_banner.clone()));
    window.set_update_available(state.available_update.is_some());
    window.set_update_downloading(state.update_downloading);
    window.set_editor_active_file(SharedString::from(
        state.editor_active_file.as_deref().unwrap_or(""),
    ));
    window.set_editor_language(SharedString::from(state.editor_language.label()));
    window.set_editor_lsp_badge(SharedString::from(state.editor_lsp_badge.clone()));
    window.set_editor_dirty(state.editor_dirty());
    let ed_files: Vec<EditorFileCard> = state
        .filtered_editor_files()
        .into_iter()
        .map(|f| EditorFileCard {
            path: SharedString::from(f.relative_path.as_str()),
            language: SharedString::from(f.language.label()),
        })
        .collect();
    window.set_editor_files(ModelRc::new(VecModel::from(ed_files)));
    let ed_comp: Vec<CompletionCard> = state
        .editor_completions
        .iter()
        .map(|c| CompletionCard {
            label: SharedString::from(c.label.as_str()),
            kind: SharedString::from(c.kind),
        })
        .collect();
    window.set_editor_completions(ModelRc::new(VecModel::from(ed_comp)));
    window.set_parallel(state.parallel);
    window.set_isolated(state.isolated);
    window.set_history_all(state.history_all_projects);
    window.set_history_show_diff(state.history_show_diff);
    window.set_history_status_label(SharedString::from(state.history_status_label()));
    window.set_selected_agent(
        state
            .selected_agent
            .min(state.agents.len().saturating_sub(1)) as i32,
    );
    let chat_presets: Vec<SharedString> = state
        .selected_provider()
        .meta()
        .presets
        .iter()
        .take(4)
        .map(|p| SharedString::from(p.id))
        .collect();
    window.set_chat_model_presets(ModelRc::new(VecModel::from(chat_presets)));
    window.set_selected_step(state.selected_step as i32);
    window.set_selected_run(state.history_selected as i32);

    let nav: Vec<NavItem> = MENU_LABELS
        .iter()
        .enumerate()
        .map(|(i, label)| NavItem {
            index: i as i32,
            label: SharedString::from(*label),
            active: i == state.tab,
        })
        .collect();
    window.set_nav(ModelRc::new(VecModel::from(nav)));

    let agents: Vec<AgentCard> = state
        .agents
        .iter()
        .map(|a| AgentCard {
            key: SharedString::from(a.key.clone()),
            title: SharedString::from(a.title.clone()),
            state_label: SharedString::from(a.state_label.clone()),
            state_color: color(a.state_rgb),
            detail: SharedString::from(a.detail.clone()),
            login_hint: SharedString::from(a.login_hint.clone()),
            available: a.available,
            checking: a.checking,
            installing: a.installing,
            install_error: a.install_error.as_str().into(),
            package: vynx_agents::install::package(a.provider).into(),
            install_kind: a.provider.meta().install_kind.label().into(),
            install_command: a.provider.meta().install_command.into(),
            auto_installable: a.provider.meta().install_kind.auto_installable(),
            custom_binary: state
                .configs
                .get(&a.provider)
                .is_some_and(|c| c.binary.is_some()),
        })
        .collect();
    let agent_names: Vec<SharedString> = state
        .agents
        .iter()
        .map(|a| SharedString::from(a.title.clone()))
        .collect();
    window.set_agents(ModelRc::new(VecModel::from(agents)));
    window.set_agent_names(ModelRc::new(VecModel::from(agent_names)));

    let steps: Vec<StepCard> = state
        .team_steps
        .iter()
        .map(|s| StepCard {
            index: s.index as i32,
            name: SharedString::from(s.name.clone()),
            agent: SharedString::from(s.agent.clone()),
            access: SharedString::from(s.access.clone()),
            status: SharedString::from(s.status.clone()),
            status_color: color(s.status_rgb),
            answer: SharedString::from(s.answer.clone()),
        })
        .collect();
    window.set_team_steps(ModelRc::new(VecModel::from(steps)));

    let runs: Vec<RunCard> = state
        .run_rows()
        .into_iter()
        .map(|r| RunCard {
            id: SharedString::from(r.id),
            task: SharedString::from(r.task),
            status: SharedString::from(r.status),
            status_color: color(r.status_rgb),
            mode: SharedString::from(r.mode),
            duration: SharedString::from(r.duration),
        })
        .collect();
    window.set_runs(ModelRc::new(VecModel::from(runs)));

    let usage: Vec<UsageCard> = state
        .usage_rows
        .iter()
        .map(|u| UsageCard {
            provider: SharedString::from(u.provider.clone()),
            calls: SharedString::from(u.calls.clone()),
            input: SharedString::from(u.input.clone()),
            output: SharedString::from(u.output.clone()),
            cost: SharedString::from(u.cost.clone()),
        })
        .collect();
    window.set_usage_rows(ModelRc::new(VecModel::from(usage)));

    let quotas: Vec<QuotaCard> = state
        .quota_rows
        .iter()
        .map(|q| QuotaCard {
            provider: SharedString::from(q.title.clone()),
            state_label: SharedString::from(q.state_label.clone()),
            state_color: color(q.state_rgb),
            summary: SharedString::from(q.summary.clone()),
            detail: SharedString::from(q.detail.clone()),
        })
        .collect();
    window.set_quota_rows(ModelRc::new(VecModel::from(quotas)));
}

fn sync_model_rows(window: &MainWindow, state: &StudioViewState) {
    let filter = window.get_model_filter().trim().to_ascii_lowercase();
    let rows: Vec<ModelCard> = state
        .model_rows()
        .into_iter()
        .enumerate()
        .filter(|(_, row)| {
            filter.is_empty()
                || row.title.to_ascii_lowercase().contains(&filter)
                || row.provider.to_ascii_lowercase().contains(&filter)
        })
        .map(|(idx, row)| ModelCard {
            index: idx as i32,
            provider: SharedString::from(row.provider),
            title: SharedString::from(row.title),
            model: SharedString::from(row.model),
        })
        .collect();
    window.set_model_rows(ModelRc::new(VecModel::from(rows)));
}

/// Populate editable fields from the model (on startup and project switch).
fn sync_editors(window: &MainWindow, state: &StudioViewState) {
    window.set_search_text(SharedString::default());
    window.set_tab(state.tab as i32);
    window.set_prompt_text(SharedString::from(state.prompt_text.clone()));
    window.set_team_task(SharedString::from(state.team_task.clone()));
    window.set_project_input(SharedString::from(state.project_input.clone()));
    window.set_model_filter(SharedString::default());
    sync_model_rows(window, state);
}

fn sync_from_storage(window: &MainWindow) {
    UI_STATE.with(|slot| {
        if let Some(rc) = slot.borrow().as_ref() {
            sync_window(window, &rc.borrow());
        }
    });
}

/// Launch the VYNX Studio window backed by [`vynx_app::Controller`].
///
/// Closing the window sends `Shutdown` to the controller: active runs are
/// cancelled and the bridge waits (up to 3s) for process trees to exit cleanly
/// and flush results to history.
pub fn run(project_arg: Option<PathBuf>) -> Result<(), slint::PlatformError> {
    let initial_project = project_arg
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));

    let ctx = ControllerContext::from_env();
    let state = StudioViewState::load_or_fallback(&initial_project, ctx.trust_store_path.clone());
    let configs = state.configs.clone();
    let _shared_state = set_ui_state(state);

    let window = MainWindow::new()?;
    sync_from_storage(&window);
    with_ui_state(|st| sync_editors(&window, st));

    let weak = window.as_weak();
    let owner = StudioBridge::spawn(ctx, move |event| {
        let weak_for_ui = weak.clone();
        // Events arrive from background controller threads — dispatch handling
        // onto the main Slint thread.
        let _ = slint::invoke_from_event_loop(move || {
            let reload_history = matches!(event, AppEvent::RunCompleted { .. });
            with_ui_state(|st| st.apply_event(&event));
            if let Some(window) = weak_for_ui.upgrade() {
                sync_from_storage(&window);
            }
            // History and token usage are the source of truth for tabs 4 and 6.
            if reload_history {
                let command = with_ui_state(|st| st.history_request());
                if let Some(command) = command {
                    send_from_ui(command);
                }
            }
        });
    })
    .ok();

    if let Some(b) = owner.as_ref() {
        b.send(Command::RefreshProbes { configs });
        b.send(Command::CheckUpdate);
        with_ui_state(|st| b.send(st.history_request()));
    } else {
        with_ui_state(|st| {
            st.status_text =
                "Failed to start background controller — runs are unavailable".to_string();
        });
    }
    let sender: Option<BridgeSender> = owner.as_ref().map(|b| b.sender());
    BRIDGE_SENDER.with(|slot| *slot.borrow_mut() = sender.clone());

    let weak_search = window.as_weak();
    window.on_search(move || {
        if let Some(window) = weak_search.upgrade() {
            with_ui_state(|st| sync_search(&window, st));
        }
    });

    let weak_chat = window.as_weak();
    window.on_new_chat(move || {
        if let Some(window) = weak_chat.upgrade() {
            with_ui_state(|st| {
                if !st.busy {
                    st.chat_lines.clear();
                    st.answer_text.clear();
                    st.active_run_label.clear();
                    st.status_text = "New chat".into();
                    window.set_prompt_text(SharedString::default());
                }
            });
            window.invoke_select_tab(state::TAB_CHAT as i32);
        }
    });

    // Navigation across the 9 sections.
    {
        let weak_for_tab = window.as_weak();
        let sender = sender.clone();
        window.on_select_tab(move |index| {
            let clamped = index.max(0) as usize;
            let auto_cmd = with_ui_state(|st| st.on_tab_selected(clamped)).flatten();
            if let Some(cmd) = auto_cmd {
                send_command(&sender, cmd);
            }
            let actual_tab = with_ui_state(|st| st.tab).unwrap_or(0);
            if let Some(window) = weak_for_tab.upgrade() {
                window.set_tab(actual_tab as i32);
                sync_from_storage(&window);
            }
        });
    }

    // -1 installs the missing agents in order; only known ProviderIds leave the UI.
    let runtime = owner.as_ref().map(|bridge| bridge.runtime.clone());
    let weak_install = window.as_weak();
    window.on_install(move |index| {
        let Some(window) = weak_install.upgrade() else {
            return;
        };
        let Some(runtime) = runtime.as_ref() else {
            set_status("Installation unavailable. Restart Studio.".into());
            sync_from_storage(&window);
            return;
        };
        let Some(queue) = with_ui_state(|st| st.begin_install(index)) else {
            return;
        };
        if queue.is_empty() {
            return;
        }
        sync_from_storage(&window);
        let weak = window.as_weak();
        runtime.spawn(async move {
            for provider in queue {
                let progress = weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(window) = progress.upgrade() {
                        set_status(format!("Installing {} CLI…", provider.title()));
                        sync_from_storage(&window);
                    }
                });
                let result = vynx_agents::install::install_latest(provider).await;
                let done = weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(window) = done.upgrade() {
                        let installed = result.is_ok();
                        with_ui_state(|st| {
                            st.finish_install(provider, result);
                            if installed {
                                send_from_ui(Command::RefreshProbes {
                                    configs: st.configs.clone(),
                                });
                            }
                        });
                        sync_from_storage(&window);
                    }
                });
            }
        });
    });

    // Re-check CLI probes on button click.
    {
        let weak_for_probe = window.as_weak();
        let sender = sender.clone();
        window.on_refresh_probes(move || {
            let cmd = with_ui_state(|st| st.mark_probing());
            if let Some(cmd) = cmd
                && !send_command(&sender, cmd)
            {
                set_status("Controller unavailable — probe not started".to_string());
            }
            if let Some(window) = weak_for_probe.upgrade() {
                sync_from_storage(&window);
            }
        });
    }

    // Refresh account quotas via official CLIs.
    {
        let weak_for_quota = window.as_weak();
        let sender = sender.clone();
        window.on_refresh_quotas(move || {
            let cmd = with_ui_state(|st| st.mark_quotas_checking());
            if let Some(cmd) = cmd
                && !send_command(&sender, cmd)
            {
                set_status("Controller unavailable — quota check not started".to_string());
            }
            if let Some(window) = weak_for_quota.upgrade() {
                sync_from_storage(&window);
            }
        });
    }

    // Select agent for chat and access check.
    {
        let weak_for_agent = window.as_weak();
        window.on_select_agent(move |index| {
            let clamped = index.max(0) as usize;
            with_ui_state(|st| {
                st.selected_agent = clamped.min(st.agents.len().saturating_sub(1));
                st.chat_model_override.clear();
            });
            if let Some(window) = weak_for_agent.upgrade() {
                window.set_selected_agent(clamped as i32);
                window.set_chat_model(SharedString::default());
                sync_from_storage(&window);
            }
        });
    }

    // One-click model preset selection inside Chat.
    {
        let weak_for_preset = window.as_weak();
        window.on_select_chat_model_preset(move |model| {
            let model_str = model.to_string();
            with_ui_state(|st| {
                st.chat_model_override = model_str.clone();
                st.status_text = if model_str.is_empty() {
                    format!(
                        "{} model reset to default (auto)",
                        st.selected_provider().title()
                    )
                } else {
                    format!(
                        "{} session model set to {model_str}",
                        st.selected_provider().title()
                    )
                };
            });
            if let Some(window) = weak_for_preset.upgrade() {
                window.set_chat_model(model);
                sync_from_storage(&window);
            }
        });
    }

    // Send task to the selected agent.
    {
        let weak_for_send = window.as_weak();
        let sender = sender.clone();
        window.on_send_prompt(move || {
            let Some(window) = weak_for_send.upgrade() else {
                return;
            };
            let prompt = window.get_prompt_text().to_string();
            let model_override = window.get_chat_model().to_string();
            match with_ui_state(|st| {
                st.chat_model_override = model_override;
                st.begin_prompt(&prompt)
            }) {
                Some(Ok(cmd)) => {
                    if send_command(&sender, cmd) {
                        window.set_prompt_text(SharedString::default());
                    } else {
                        with_ui_state(|st| {
                            st.busy = false;
                            st.active_run_id = None;
                            st.status_text = "Controller unavailable — run not started".to_string();
                        });
                    }
                }
                Some(Err(msg)) => set_status(msg),
                None => {}
            }
            sync_from_storage(&window);
        });
    }

    // Cancel active run.
    {
        let weak_for_cancel = window.as_weak();
        let sender = sender.clone();
        window.on_cancel_run(move || {
            let cmd = with_ui_state(|st| st.cancel_run()).flatten();
            if let Some(cmd) = cmd {
                send_command(&sender, cmd);
            }
            if let Some(window) = weak_for_cancel.upgrade() {
                sync_from_storage(&window);
            }
        });
    }

    // Isolated worktree for a single run.
    {
        let weak_for_isolated = window.as_weak();
        window.on_toggle_isolated(move || {
            with_ui_state(|st| st.toggle_isolated());
            if let Some(window) = weak_for_isolated.upgrade() {
                sync_from_storage(&window);
            }
        });
    }

    // Start role team run.
    {
        let weak_for_team = window.as_weak();
        let sender = sender.clone();
        window.on_start_team(move || {
            let Some(window) = weak_for_team.upgrade() else {
                return;
            };
            let task = window.get_team_task().to_string();
            match with_ui_state(|st| st.begin_team(&task)) {
                Some(Ok(cmd)) => {
                    if send_command(&sender, cmd) {
                        window.set_team_task(SharedString::default());
                    } else {
                        with_ui_state(|st| {
                            st.busy = false;
                            st.active_run_id = None;
                            st.status_text = "Controller unavailable — run not started".to_string();
                        });
                    }
                }
                Some(Err(msg)) => set_status(msg),
                None => {}
            }
            sync_from_storage(&window);
        });
    }

    // Cancel a single team step.
    {
        let weak_for_cancel_step = window.as_weak();
        let sender = sender.clone();
        window.on_cancel_step(move |step| {
            let cmd = with_ui_state(|st| st.cancel_step(step.max(1) as usize)).flatten();
            if let Some(cmd) = cmd {
                send_command(&sender, cmd);
            }
            if let Some(window) = weak_for_cancel_step.upgrade() {
                sync_from_storage(&window);
            }
        });
    }

    // Select a team step.
    {
        let weak_for_step = window.as_weak();
        window.on_select_step(move |index| {
            with_ui_state(|st| st.selected_step = index.max(0) as usize);
            if let Some(window) = weak_for_step.upgrade() {
                window.set_selected_step(index);
                sync_from_storage(&window);
            }
        });
    }

    // Team modes: parallelism and merge strategy.
    {
        let weak_for_parallel = window.as_weak();
        window.on_toggle_parallel(move || {
            with_ui_state(|st| st.toggle_parallel());
            if let Some(window) = weak_for_parallel.upgrade() {
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_for_merge = window.as_weak();
        window.on_cycle_merge(move || {
            with_ui_state(|st| st.cycle_merge());
            if let Some(window) = weak_for_merge.upgrade() {
                sync_from_storage(&window);
            }
        });
    }

    // Settings editor: cycle default access and save with conflict detection.
    {
        let weak_for_access = window.as_weak();
        window.on_cycle_access(move || {
            with_ui_state(|st| st.cycle_default_access());
            if let Some(window) = weak_for_access.upgrade() {
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_step_agent = window.as_weak();
        window.on_cycle_team_step_agent(move |idx| {
            with_ui_state(|st| st.cycle_team_step_agent(idx.max(0) as usize));
            if let Some(window) = weak_step_agent.upgrade() {
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_step_access = window.as_weak();
        window.on_cycle_team_step_access(move |idx| {
            with_ui_state(|st| st.cycle_team_step_access(idx.max(0) as usize));
            if let Some(window) = weak_step_access.upgrade() {
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_add_step = window.as_weak();
        window.on_add_team_step(move || {
            with_ui_state(|st| st.add_team_step());
            if let Some(window) = weak_add_step.upgrade() {
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_remove_step = window.as_weak();
        window.on_remove_team_step(move |idx| {
            with_ui_state(|st| st.remove_team_step(idx.max(0) as usize));
            if let Some(window) = weak_remove_step.upgrade() {
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_ed_refresh = window.as_weak();
        window.on_editor_refresh_files(move || {
            with_ui_state(|st| st.refresh_editor_files());
            if let Some(window) = weak_ed_refresh.upgrade() {
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_ed_filter = window.as_weak();
        window.on_editor_filter_changed(move || {
            if let Some(window) = weak_ed_filter.upgrade() {
                let q = window.get_editor_file_filter().to_string();
                with_ui_state(|st| st.editor_file_filter = q);
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_ed_open = window.as_weak();
        window.on_editor_open_file(move |rel| {
            let content = with_ui_state(|st| {
                st.open_editor_file(rel.as_str());
                st.editor_content.clone()
            });
            if let Some(window) = weak_ed_open.upgrade() {
                if let Some(content) = content {
                    window.set_editor_content(SharedString::from(content));
                }
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_ed_edit = window.as_weak();
        window.on_editor_content_changed(move || {
            if let Some(window) = weak_ed_edit.upgrade() {
                let text = window.get_editor_content().to_string();
                with_ui_state(|st| st.update_editor_content(text));
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_ed_comp = window.as_weak();
        window.on_editor_apply_completion(move |idx| {
            if idx >= 0
                && let Some(Some(updated)) =
                    with_ui_state(|st| st.apply_editor_completion(idx as usize))
                && let Some(window) = weak_ed_comp.upgrade()
            {
                window.set_editor_content(SharedString::from(updated));
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_ed_save = window.as_weak();
        window.on_editor_save(move || {
            with_ui_state(|st| st.save_editor_file());
            if let Some(window) = weak_ed_save.upgrade() {
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_ed_reload = window.as_weak();
        window.on_editor_reload(move || {
            let content = with_ui_state(|st| {
                if let Some(rel) = st.editor_active_file.clone() {
                    st.open_editor_file(&rel);
                }
                st.editor_content.clone()
            });
            if let Some(window) = weak_ed_reload.upgrade() {
                if let Some(content) = content {
                    window.set_editor_content(SharedString::from(content));
                }
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_ed_create = window.as_weak();
        window.on_editor_create_file(move || {
            if let Some(window) = weak_ed_create.upgrade() {
                let rel = window.get_editor_new_file().to_string();
                let content = with_ui_state(|st| {
                    st.create_editor_file(&rel);
                    st.editor_content.clone()
                });
                window.set_editor_new_file(SharedString::default());
                if let Some(content) = content {
                    window.set_editor_content(SharedString::from(content));
                }
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_ed_ask = window.as_weak();
        window.on_editor_ask_agent(move || {
            if let Some(Some(prompt)) = with_ui_state(|st| st.ask_agent_about_active_file())
                && let Some(window) = weak_ed_ask.upgrade()
            {
                window.set_prompt_text(SharedString::from(prompt));
                window.set_tab(state::TAB_CHAT as i32);
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_update = window.as_weak();
        let sender = sender.clone();
        window.on_download_update(move || {
            let cmd = with_ui_state(|st| st.begin_download_update()).flatten();
            if let Some(cmd) = cmd {
                send_command(&sender, cmd);
            }
            if let Some(window) = weak_update.upgrade() {
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_installed_filter = window.as_weak();
        window.on_toggle_installed_filter(move || {
            with_ui_state(|st| st.toggle_show_only_installed());
            if let Some(window) = weak_installed_filter.upgrade() {
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_preset = window.as_weak();
        window.on_apply_team_preset(move |idx| {
            if idx >= 0 {
                with_ui_state(|st| st.apply_team_preset(idx as usize));
                if let Some(window) = weak_preset.upgrade() {
                    sync_from_storage(&window);
                }
            }
        });
    }
    {
        let weak_cycle_model = window.as_weak();
        window.on_cycle_model_preset(move |idx| {
            if idx >= 0 {
                with_ui_state(|st| st.cycle_provider_model_preset(idx as usize));
                if let Some(window) = weak_cycle_model.upgrade() {
                    with_ui_state(|st| sync_model_rows(&window, st));
                    sync_from_storage(&window);
                }
            }
        });
    }
    {
        window.on_model_changed(move |idx, val| {
            if idx >= 0 {
                with_ui_state(|st| st.set_provider_model(idx as usize, val.to_string()));
            }
        });
    }
    {
        let weak_reset_model = window.as_weak();
        window.on_reset_model(move |idx| {
            if idx >= 0 {
                with_ui_state(|st| st.set_provider_model(idx as usize, String::new()));
                if let Some(window) = weak_reset_model.upgrade() {
                    with_ui_state(|st| sync_model_rows(&window, st));
                    sync_from_storage(&window);
                }
            }
        });
    }
    {
        let weak_filter_model = window.as_weak();
        window.on_model_filter_changed(move || {
            if let Some(window) = weak_filter_model.upgrade() {
                with_ui_state(|st| sync_model_rows(&window, st));
            }
        });
    }
    {
        let weak_for_settings = window.as_weak();
        let sender = sender.clone();
        window.on_save_settings(move || {
            let Some(window) = weak_for_settings.upgrade() else {
                return;
            };
            let cmd = with_ui_state(|st| st.save_current_settings());
            if let Some(cmd) = cmd {
                send_command(&sender, cmd);
            }
            with_ui_state(|st| sync_model_rows(&window, st));
            sync_from_storage(&window);
        });
    }

    // Project trust.
    {
        let weak_for_grant = window.as_weak();
        let sender = sender.clone();
        window.on_grant_trust(move || {
            let cmd = with_ui_state(|st| st.grant_trust());
            if let Some(cmd) = cmd {
                send_command(&sender, cmd);
            }
            if let Some(window) = weak_for_grant.upgrade() {
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_for_revoke = window.as_weak();
        let sender = sender.clone();
        window.on_revoke_trust(move || {
            let cmd = with_ui_state(|st| st.revoke_trust());
            if let Some(cmd) = cmd {
                send_command(&sender, cmd);
            }
            if let Some(window) = weak_for_revoke.upgrade() {
                sync_from_storage(&window);
            }
        });
    }

    // History: refresh, scope, record selection.
    {
        let weak_for_history = window.as_weak();
        let sender = sender.clone();
        window.on_load_history(move || {
            let cmd = with_ui_state(|st| st.load_history());
            if let Some(cmd) = cmd {
                send_command(&sender, cmd);
            }
            if let Some(window) = weak_for_history.upgrade() {
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_for_scope = window.as_weak();
        let sender = sender.clone();
        window.on_toggle_history_scope(move || {
            let cmd = with_ui_state(|st| st.toggle_history_scope());
            if let Some(cmd) = cmd {
                send_command(&sender, cmd);
            }
            if let Some(window) = weak_for_scope.upgrade() {
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_for_diff = window.as_weak();
        window.on_toggle_history_diff(move || {
            with_ui_state(|st| st.toggle_history_diff());
            if let Some(window) = weak_for_diff.upgrade() {
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_for_status = window.as_weak();
        window.on_cycle_history_status(move || {
            with_ui_state(|st| st.cycle_history_status());
            if let Some(window) = weak_for_status.upgrade() {
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_for_search = window.as_weak();
        window.on_history_search_changed(move || {
            if let Some(window) = weak_for_search.upgrade() {
                let query = window.get_history_search().to_string();
                with_ui_state(|st| st.set_history_query(query));
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_for_export = window.as_weak();
        window.on_export_selected_run(move || {
            with_ui_state(|st| {
                if let Err(err) = st.export_selected_run_markdown() {
                    st.status_text = err;
                }
            });
            if let Some(window) = weak_for_export.upgrade() {
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_for_delete = window.as_weak();
        let sender = sender.clone();
        window.on_delete_selected_run(move || {
            let cmd = with_ui_state(|st| st.delete_selected_run()).flatten();
            if let Some(cmd) = cmd {
                send_command(&sender, cmd);
            }
            if let Some(window) = weak_for_delete.upgrade() {
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak_for_run = window.as_weak();
        window.on_select_run(move |index| {
            with_ui_state(|st| st.history_selected = index.max(0) as usize);
            if let Some(window) = weak_for_run.upgrade() {
                window.set_selected_run(index);
                sync_from_storage(&window);
            }
        });
    }

    // Prune orphaned worktrees.
    {
        let sender = sender.clone();
        window.on_prune_worktrees(move || {
            let cmd = with_ui_state(|st| st.prune_worktrees());
            if let Some(cmd) = cmd {
                send_command(&sender, cmd);
            }
        });
    }

    // Live access check for the selected agent (read-only, uses quota).
    {
        let weak_for_access = window.as_weak();
        let sender = sender.clone();
        window.on_run_access_check(move || {
            let provider = with_ui_state(|st| st.selected_provider()).unwrap_or(ProviderId::Codex);
            match with_ui_state(|st| st.begin_access_check(provider)) {
                Some(Ok(cmd)) => {
                    send_command(&sender, cmd);
                }
                Some(Err(msg)) => set_status(msg),
                None => {}
            }
            if let Some(window) = weak_for_access.upgrade() {
                sync_from_storage(&window);
            }
        });
    }

    // Open native folder picker for Switch Project without blocking the UI thread.
    {
        let weak_for_browse = window.as_weak();
        let sender = sender.clone();
        window.on_browse_project(move || {
            let busy = with_ui_state(|st| st.busy || st.installing()).unwrap_or(true);
            if busy {
                if let Some(window) = weak_for_browse.upgrade() {
                    window.set_project_feedback(SharedString::from(
                        "Cannot switch project while a task or installation is running.",
                    ));
                }
                return;
            }
            let current = with_ui_state(|st| st.project.clone()).unwrap_or_default();
            let weak = weak_for_browse.clone();
            let sender = sender.clone();
            std::thread::spawn(move || {
                let picked = pick_project_folder(&current);
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(window) = weak.upgrade() else {
                        return;
                    };
                    if let Some(folder) = picked {
                        window.set_project_input(SharedString::from(folder.display().to_string()));
                        switch_to_project(&window, &sender, &folder);
                    }
                });
            });
        });
    }

    // Switch project only while idle.
    {
        let weak_for_switch = window.as_weak();
        let sender = sender.clone();
        window.on_switch_project(move || {
            let Some(window) = weak_for_switch.upgrade() else {
                return;
            };
            let input = window.get_project_input().to_string();
            let trimmed = input.trim().trim_matches('"').trim_matches('\'').trim();
            if trimmed.is_empty() {
                window.set_project_feedback(SharedString::from(
                    "Please enter a project directory path or click Browse…",
                ));
                with_ui_state(|st| st.status_text = "Specify a project directory".to_string());
                sync_from_storage(&window);
                return;
            }
            switch_to_project(&window, &sender, PathBuf::from(trimmed).as_path());
        });
    }

    // Studio Constructor & Theme controls (0.5.4.1).
    {
        let weak = window.as_weak();
        window.on_toggle_theme(move || {
            with_ui_state(|st| st.toggle_theme());
            if let Some(window) = weak.upgrade() {
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak = window.as_weak();
        window.on_set_light_theme(move |light| {
            with_ui_state(|st| st.set_light_theme(light));
            if let Some(window) = weak.upgrade() {
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak = window.as_weak();
        window.on_toggle_module(move |key| {
            let tab = with_ui_state(|st| {
                st.toggle_module(key.as_str());
                st.tab
            });
            if let Some(window) = weak.upgrade() {
                if let Some(t) = tab {
                    window.set_tab(t as i32);
                }
                sync_from_storage(&window);
            }
        });
    }
    {
        let weak = window.as_weak();
        window.on_apply_studio_preset(move |idx| {
            let tab = with_ui_state(|st| {
                st.apply_studio_preset(idx.max(0) as usize);
                st.tab
            });
            if let Some(window) = weak.upgrade() {
                if let Some(t) = tab {
                    window.set_tab(t as i32);
                }
                sync_from_storage(&window);
            }
        });
    }

    window.run()?;

    if let Some(mut b) = owner {
        b.stop();
    }
    BRIDGE_SENDER.with(|slot| slot.borrow_mut().take());
    UI_STATE.with(|slot| slot.borrow_mut().take());
    Ok(())
}

fn switch_to_project(window: &MainWindow, sender: &Option<BridgeSender>, target: &std::path::Path) {
    let busy = with_ui_state(|st| st.busy || st.installing()).unwrap_or(true);
    if busy {
        let msg = "Switching projects is only available while idle.";
        window.set_project_feedback(SharedString::from(msg));
        with_ui_state(|st| st.status_text = msg.to_string());
        sync_from_storage(window);
        return;
    }
    if !target.exists() {
        let msg = format!("Directory not found: {}", target.display());
        window.set_project_feedback(SharedString::from(msg.as_str()));
        with_ui_state(|st| st.status_text = msg);
        sync_from_storage(window);
        return;
    }
    if !target.is_dir() {
        let msg = format!("Path is not a directory: {}", target.display());
        window.set_project_feedback(SharedString::from(msg.as_str()));
        with_ui_state(|st| st.status_text = msg);
        sync_from_storage(window);
        return;
    }
    let next = with_ui_state(|st| st.reload_project(target));
    if let Some(mut next) = next {
        let name = next.project_name.clone();
        let path_str = next.project.display().to_string();
        next.status_text = format!("Switched to project: {name}");
        let configs = next.configs.clone();
        send_command(sender, next.history_request());
        set_ui_state(next);
        window.set_project_input(SharedString::from(path_str));
        window.set_project_feedback(SharedString::from(format!("Switched to {name}.")));
        sync_from_storage(window);
        with_ui_state(|st| sync_editors(window, st));
        send_command(sender, Command::RefreshProbes { configs });
    }
}

/// Open a native OS folder picker with zero external dependencies.
fn pick_project_folder(initial: &std::path::Path) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let init_escaped = initial.display().to_string().replace('\'', "''");
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
             $d.Description = 'Select a project folder for VYNX Studio'; \
             $d.ShowNewFolderButton = $true; \
             if (Test-Path '{init_escaped}') {{ $d.SelectedPath = '{init_escaped}' }}; \
             if ($d.ShowDialog() -eq 'OK') {{ [Console]::Out.Write($d.SelectedPath) }}"
        );
        let output = std::process::Command::new("powershell")
            .args(["-NoProfile", "-STA", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
        (!path.is_empty()).then(|| PathBuf::from(path))
    }
    #[cfg(target_os = "macos")]
    {
        let output = std::process::Command::new("osascript")
            .args([
                "-e",
                "POSIX path of (choose folder with prompt \"Select a project folder for VYNX Studio\")",
            ])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
        (!path.is_empty()).then(|| PathBuf::from(path))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = initial;
        let output = std::process::Command::new("zenity")
            .args([
                "--file-selection",
                "--directory",
                "--title=Select project folder",
            ])
            .output()
            .ok()
            .or_else(|| {
                std::process::Command::new("kdialog")
                    .args(["--getexistingdirectory"])
                    .output()
                    .ok()
            })?;
        if !output.status.success() {
            return None;
        }
        let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
        (!path.is_empty()).then(|| PathBuf::from(path))
    }
}
