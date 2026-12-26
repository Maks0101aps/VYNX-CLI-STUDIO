//! VYNX Studio — графическая оболочка VYNX на Slint.
//!
//! На шаге 2 из релиза 0.4.0 здесь уже есть тёмная тема VYNX, карточки провайдеров
//! с живым probe, блок доверия проекту, одиночный чат-запуск и отмена через общий
//! [`vynx_app::Controller`]. Полноценный набор экранов (команда, история/diff,
//! настройки, статистика токенов, переключение проекта) — шаг 3.
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use slint::{ComponentHandle, SharedString};
use vynx_app::{Command, ControllerContext};

use crate::bridge::{BridgeSender, StudioBridge};
use crate::state::StudioViewState;

slint::include_modules!();

pub mod bridge;
pub mod state;

thread_local! {
    /// Состояние живёт строго в UI-потоке Slint; фоновый поток получает к нему
    /// доступ только через замыкания, поставленные в очередь главного потока.
    static UI_STATE: RefCell<Option<Rc<RefCell<StudioViewState>>>> = const { RefCell::new(None) };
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

fn sync_window(window: &MainWindow, state: &StudioViewState) {
    window.set_project_path(SharedString::from(state.project.display().to_string()));
    window.set_project_name(SharedString::from(state.project_name.clone()));
    let badge = state.trust_badge();
    window.set_trust_label(SharedString::from(badge.label));
    window.set_trust_color(slint::Color::from_rgb_u8(
        badge.rgb.0,
        badge.rgb.1,
        badge.rgb.2,
    ));
    window.set_trust_can_grant(badge.can_grant);
    window.set_status_text(SharedString::from(state.status_text.clone()));
    window.set_answer_text(SharedString::from(state.answer_text.clone()));
    window.set_busy(state.busy);
    window.set_active_run_label(SharedString::from(state.active_run_label.clone()));
    window.set_prompt_text(SharedString::from(state.prompt_text.clone()));

    let cards: Vec<AgentCard> = state
        .agents
        .iter()
        .map(|a| AgentCard {
            key: a.key.clone().into(),
            title: a.title.clone().into(),
            detail: a.detail.clone().into(),
            available: a.available,
            checking: a.checking,
        })
        .collect();
    window.set_agents(slint::ModelRc::new(slint::VecModel::from(cards)));
}

fn sync_from_storage(window: &MainWindow) {
    UI_STATE.with(|slot| {
        if let Some(rc) = slot.borrow().as_ref() {
            sync_window(window, &rc.borrow());
        }
    });
}

/// Запустить окно VYNX Studio с фоновым `Controller` из `vynx-app`.
///
/// При закрытии окна посылается `Shutdown` в контроллер: активные запуски
/// отменяются, а мост ждёт (до 3 с) корректной остановки деревьев процессов
/// и записи итогов в историю.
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

    let weak = window.as_weak();
    let owner = StudioBridge::spawn(ctx, move |event| {
        let weak_for_ui = weak.clone();
        // События приходят из фоновых потоков контроллера — перекладываем их
        // обработку на главный поток Slint.
        let _ = slint::invoke_from_event_loop(move || {
            with_ui_state(|st| st.apply_event(&event));
            if let Some(window) = weak_for_ui.upgrade() {
                sync_from_storage(&window);
            }
        });
    })
    .ok();

    if let Some(b) = owner.as_ref() {
        b.send(Command::RefreshProbes { configs });
    } else {
        with_ui_state(|st| {
            st.status_text =
                "Не удалось запустить фоновый контроллер — запуски недоступны".to_string();
        });
    }
    let sender: Option<BridgeSender> = owner.as_ref().map(|b| b.sender());

    // Перепроверка CLI по кнопке.
    {
        let weak_for_probe = window.as_weak();
        let sender = sender.clone();
        window.on_refresh_probes(move || {
            with_ui_state(|st| {
                st.mark_probing();
                if let Some(sender) = &sender {
                    sender.send(Command::RefreshProbes {
                        configs: st.configs.clone(),
                    });
                } else {
                    st.status_text = "Контроллер недоступен — проверка не запущена".to_string();
                }
            });
            if let Some(window) = weak_for_probe.upgrade() {
                sync_from_storage(&window);
            }
        });
    }

    // Отправка задачи выбранному агенту.
    {
        let weak_for_send = window.as_weak();
        let sender = sender.clone();
        window.on_send_prompt(move || {
            let Some(window) = weak_for_send.upgrade() else {
                return;
            };
            let prompt = window.get_prompt_text().to_string();
            let selected = window.get_selected_agent().max(0) as usize;
            let spec = with_ui_state(|st| {
                st.selected_agent = selected.min(st.agents.len().saturating_sub(1));
                st.prompt_text = prompt;
                st.begin_prompt(&st.prompt_text.clone())
            });
            match spec {
                Some(Ok(spec)) => {
                    let sent = sender
                        .as_ref()
                        .is_some_and(|s| s.send(Command::StartRun(spec)));
                    if !sent {
                        with_ui_state(|st| {
                            st.busy = false;
                            st.active_run_id = None;
                            st.status_text =
                                "Контроллер недоступен — запуск не выполнен".to_string();
                        });
                    }
                }
                Some(Err(msg)) => {
                    with_ui_state(|st| st.status_text = msg);
                }
                None => {}
            }
            sync_from_storage(&window);
        });
    }

    // Отмена активного запуска.
    {
        let weak_for_cancel = window.as_weak();
        let sender = sender.clone();
        window.on_cancel_run(move || {
            with_ui_state(|st| {
                if let Some(run_id) = st.active_run_id.clone() {
                    let sent = sender.as_ref().is_some_and(|s| {
                        s.send(Command::CancelRun {
                            run_id: run_id.clone(),
                        })
                    });
                    let short = &run_id[..run_id.len().min(8)];
                    st.status_text = if sent {
                        format!("Останавливаю запуск {short} и дерево его процессов…")
                    } else {
                        "Не удалось отправить команду отмены".to_string()
                    };
                }
            });
            if let Some(window) = weak_for_cancel.upgrade() {
                sync_from_storage(&window);
            }
        });
    }

    // Подтверждение доверия к текущим разрешениям проекта.
    {
        let weak_for_grant = window.as_weak();
        let sender = sender.clone();
        window.on_grant_trust(move || {
            with_ui_state(|st| {
                let sent = sender.as_ref().is_some_and(|s| {
                    s.send(Command::GrantTrust {
                        project: st.project.clone(),
                        config: st.project_config.clone(),
                    })
                });
                if sent {
                    st.status_text = "Сохраняю подтверждение доверия…".to_string();
                }
            });
            if let Some(window) = weak_for_grant.upgrade() {
                sync_from_storage(&window);
            }
        });
    }

    window.run()?;

    if let Some(mut b) = owner {
        b.stop();
    }
    UI_STATE.with(|slot| slot.borrow_mut().take());
    Ok(())
}
