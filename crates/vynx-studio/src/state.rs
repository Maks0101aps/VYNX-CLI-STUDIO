//! UI-независимое состояние окна Studio: проект, доверие, статусы агентов и активный запуск.
//!
//! Модель ничего не знает про Slint и токенайм: события [`AppEvent`] обновляют
//! структуру, а UI-слой просто переносит поля в свойства `MainWindow`.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use vynx_agents::{AgentEvent, RunEvent};
use vynx_app::ops::{self, ProjectBundle};
use vynx_app::{AppEvent, RunSpec};
use vynx_core::config::{ProjectConfig, ProviderConfig};
use vynx_core::trust::TrustState;
use vynx_core::{AccessMode, ProviderId};

/// Параметры представления одной карточки агента.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentView {
    pub provider: ProviderId,
    pub key: String,
    pub title: String,
    pub detail: String,
    pub available: bool,
    pub checking: bool,
}

/// Визуальное описание плашки доверия: текст, RGB-цвет и доступность кнопки подтверждения.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustBadge {
    pub label: String,
    pub rgb: (u8, u8, u8),
    pub can_grant: bool,
}

#[derive(Debug)]
pub struct StudioViewState {
    pub project: PathBuf,
    pub trust_store_path: PathBuf,
    pub project_name: String,
    pub project_config: ProjectConfig,
    pub configs: BTreeMap<ProviderId, ProviderConfig>,
    pub trust: TrustState,
    pub agents: Vec<AgentView>,
    pub selected_agent: usize,
    pub prompt_text: String,
    pub answer_text: String,
    pub status_text: String,
    pub busy: bool,
    pub active_run_id: Option<String>,
    pub active_run_label: String,
}

impl StudioViewState {
    /// Собрать начальное состояние из окружения проекта.
    ///
    /// Если каталог недоступен или конфиг битый, окно всё равно открывается
    /// с конфигом по умолчанию и сообщением об ошибке в строке статуса —
    /// запуск всё равно повторно проверит конфиг и доверие на стороне `vynx-app`.
    pub fn load_or_fallback(project: &Path, trust_store_path: PathBuf) -> Self {
        match load_bundle(project, &trust_store_path) {
            Ok(state) => state,
            Err(err) => {
                let mut state = Self::from_bundle(
                    canonical_or_self(project),
                    trust_store_path,
                    None,
                    (
                        ProjectConfig::default(),
                        BTreeMap::new(),
                        None,
                        TrustState::NotRequired,
                    ),
                );
                state.status_text = format!("Не удалось прочитать конфиг проекта: {err}");
                state
            }
        }
    }

    pub fn from_bundle(
        project: PathBuf,
        trust_store_path: PathBuf,
        project_cfg_name: Option<String>,
        bundle: ProjectBundle,
    ) -> Self {
        let (project_config, configs, _original, trust) = bundle;
        let project_name = project_cfg_name.unwrap_or_else(|| {
            project
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| project.display().to_string())
        });
        let agents = ProviderId::ALL
            .into_iter()
            .map(|provider| AgentView {
                provider,
                key: provider.as_str().to_string(),
                title: provider.title().to_string(),
                detail: "Ожидание проверки версии CLI".to_string(),
                available: false,
                checking: true,
            })
            .collect();
        Self {
            project,
            trust_store_path,
            project_name,
            project_config,
            configs,
            trust,
            agents,
            selected_agent: 0,
            prompt_text: String::new(),
            answer_text:
                "Задайте вопрос или поручите изменение в проекте.\nАгент запускается официальным CLI без хранения ключей в VYNX."
                    .to_string(),
            status_text: "Готово к работе. Проверяю доступность агентов…".to_string(),
            busy: false,
            active_run_id: None,
            active_run_label: String::new(),
        }
    }

    pub fn selected_provider(&self) -> ProviderId {
        self.agents
            .get(self.selected_agent)
            .map(|a| a.provider)
            .unwrap_or(ProviderId::Codex)
    }

    pub fn trust_badge(&self) -> TrustBadge {
        match &self.trust {
            TrustState::NotRequired => TrustBadge {
                label: "Доверие не требуется (безопасные права)".to_string(),
                rgb: (52, 211, 153),
                can_grant: false,
            },
            TrustState::Trusted { .. } => TrustBadge {
                label: "Доверие к проекту подтверждено".to_string(),
                rgb: (52, 211, 153),
                can_grant: false,
            },
            TrustState::Untrusted => TrustBadge {
                label: "Проект не подтверждён — подтвердите доступ перед записью".to_string(),
                rgb: (251, 191, 36),
                can_grant: true,
            },
            TrustState::Changed { .. } => TrustBadge {
                label: "Разрешения изменились — требуется повторное подтверждение".to_string(),
                rgb: (248, 113, 113),
                can_grant: true,
            },
        }
    }

    pub fn mark_probing(&mut self) {
        for agent in &mut self.agents {
            agent.checking = true;
        }
        self.status_text = "Проверяю установленные CLI агентов…".to_string();
    }

    /// Подготовить одиночный запуск и сразу перевести модель в состояние «выполняется».
    pub fn begin_prompt(&mut self, prompt: &str) -> Result<RunSpec, String> {
        let task = prompt.trim();
        if task.is_empty() {
            return Err("Введите задачу перед отправкой".to_string());
        }
        if self.busy {
            return Err(
                "Уже есть активный запуск — дождитесь завершения или нажмите «Остановить»"
                    .to_string(),
            );
        }
        let provider = self.selected_provider();
        let access: AccessMode = self
            .project_config
            .default_access
            .unwrap_or(AccessMode::ReadOnly);
        let mut spec = RunSpec::single(
            self.project.clone(),
            self.configs.clone(),
            provider,
            task.to_string(),
            access,
        );
        if let Some(model) = self
            .configs
            .get(&provider)
            .and_then(|c| c.model.clone())
            .filter(|m| !m.trim().is_empty())
        {
            spec.model = Some(model);
        }
        self.busy = true;
        self.prompt_text.clear();
        self.active_run_label = format!("{} · {}", provider.title(), short_id(&spec.id));
        self.active_run_id = Some(spec.id.clone());
        self.answer_text = format!("Задача для {}:\n{}\n\nОтправляю…", provider.title(), task);
        self.status_text = "Предпроверка доверия, доступности CLI и рабочей копии…".to_string();
        Ok(spec)
    }

    pub fn apply_event(&mut self, event: &AppEvent) {
        match event {
            AppEvent::ProbeFinished(status) => {
                if let Some(agent) = self
                    .agents
                    .iter_mut()
                    .find(|a| a.provider == status.provider)
                {
                    agent.checking = false;
                    agent.available = status.available;
                    agent.detail = if let Some(version) = status.version.clone() {
                        version
                    } else if let Some(err) = status.error.clone() {
                        err
                    } else {
                        format!("Программа `{}` не найдена", status.requested)
                    };
                }
            }
            AppEvent::RunPrepared { run_id } if self.is_active(run_id) => {
                self.status_text = "Запуск подготовлен, агент начинает работу…".to_string();
            }
            AppEvent::StepStarted { run_id, index } if self.is_active(run_id) => {
                self.status_text = format!("Выполняется шаг {}…", index + 1);
            }
            AppEvent::RunEvent { run_id, event } if self.is_active(run_id) => {
                self.status_text = match event {
                    RunEvent::Agent {
                        event: AgentEvent::Progress { message },
                        ..
                    } => message.trim().to_string(),
                    RunEvent::Agent {
                        event: AgentEvent::Error { message },
                        ..
                    } => {
                        format!("Предупреждение: {}", message.trim())
                    }
                    RunEvent::Stderr { line, .. } => line.trim().to_string(),
                };
            }
            AppEvent::StepFinished { run_id, step } if self.is_active(run_id) => {
                if let Some(resp) = step
                    .final_response
                    .as_ref()
                    .filter(|r| !r.trim().is_empty())
                {
                    self.answer_text.clone_from(resp);
                } else if let Some(err) = &step.error {
                    self.answer_text = format!("{}\n\n{}", step.status.label_ru(), err);
                }
            }
            AppEvent::RunCompleted {
                run_id,
                record,
                exec_error,
            } if self.is_active(run_id) => {
                self.busy = false;
                self.active_run_id = None;
                let label = format!("{} · {}", record.status.label_ru(), short_id(&record.id));
                self.active_run_label = label.clone();
                if let Some(err) = exec_error.as_ref().or(record.error.as_ref()) {
                    self.status_text = format!("{label}: {err}");
                    if !self.answer_text.contains(err.as_str()) {
                        self.answer_text = format!("{}\n\n{err}", self.answer_text);
                    }
                } else {
                    self.status_text = label;
                    if record.status.is_success()
                        && let Some(step) = record.steps.last()
                        && let Some(resp) = &step.final_response
                    {
                        self.answer_text.clone_from(resp);
                    }
                }
            }
            AppEvent::TrustUpdated { project, outcome } if project == &self.project => {
                match outcome {
                    Ok(change) => {
                        self.trust = change.state.clone();
                        self.status_text = change.message.clone();
                    }
                    Err(err) => self.status_text = format!("Ошибка изменения доверия: {err}"),
                }
            }
            AppEvent::ConfigSaved { project, outcome } if project == &self.project => match outcome
            {
                Ok(saved) => {
                    self.project_config = saved.config.clone();
                    self.configs = saved.configs.clone();
                    self.trust = saved.trust_state.clone();
                    self.status_text = "Настройки проекта сохранены".to_string();
                }
                Err(err) => self.status_text = format!("Не удалось сохранить настройки: {err}"),
            },
            _ => {}
        }
    }

    fn is_active(&self, run_id: &str) -> bool {
        self.active_run_id.as_deref() == Some(run_id)
    }
}

fn load_bundle(project: &Path, trust_store_path: &Path) -> Result<StudioViewState, String> {
    let canonical = vynx_app::helpers::canonical_project(project).map_err(|e| e.to_string())?;
    let bundle =
        ops::load_project_bundle(&canonical, trust_store_path).map_err(|e| e.to_string())?;
    let name = bundle.0.name.clone().filter(|n| !n.trim().is_empty());
    Ok(StudioViewState::from_bundle(
        canonical,
        trust_store_path.to_path_buf(),
        name,
        bundle,
    ))
}

fn canonical_or_self(project: &Path) -> PathBuf {
    vynx_app::helpers::canonical_project(project).unwrap_or_else(|_| project.to_path_buf())
}

fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_load_keeps_window_usable_and_reports_error() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root =
            std::env::temp_dir().join(format!("vynx-studio-state-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        // Файл вместо каталога — canonical_project вернёт ProjectNotDir.
        let file_path = root.join("not-a-dir");
        std::fs::write(&file_path, b"file").unwrap();
        let mut state = StudioViewState::load_or_fallback(&file_path, root.join("trust.json"));
        assert!(state.status_text.contains("Не удалось прочитать конфиг"));
        assert_eq!(state.agents.len(), 3);
        let err = state.begin_prompt("   ").unwrap_err();
        assert!(err.contains("Введите задачу"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn prompt_lifecycle_and_event_updates() {
        let dir = PathBuf::from("C:/vynx-demo-project");
        let mut state = StudioViewState::from_bundle(
            dir.clone(),
            dir.join("trust.json"),
            None,
            (
                ProjectConfig::default(),
                BTreeMap::new(),
                None,
                TrustState::NotRequired,
            ),
        );
        assert_eq!(state.selected_provider(), ProviderId::Codex);
        state.selected_agent = 1;
        assert_eq!(state.selected_provider(), ProviderId::Gemini);

        let spec = state.begin_prompt("  Опиши структуру проекта  ").unwrap();
        assert!(state.busy);
        assert_eq!(state.prompt_text, "");
        assert!(
            state.begin_prompt("вторая").is_err(),
            "одновременный второй запуск запрещён"
        );

        state.apply_event(&AppEvent::RunEvent {
            run_id: spec.id.clone(),
            event: RunEvent::Agent {
                provider: ProviderId::Gemini,
                event: AgentEvent::progress("читаю Cargo.toml"),
            },
        });
        assert_eq!(state.status_text, "читаю Cargo.toml");

        // Событие чужого запуска игнорируется.
        state.apply_event(&AppEvent::RunPrepared {
            run_id: "other".to_string(),
        });

        state.apply_event(&AppEvent::RunCompleted {
            run_id: spec.id.clone(),
            record: Box::new(vynx_core::RunRecord::new_pending(
                spec.id.clone(),
                vynx_core::RunKind::Single,
                "Опиши структуру проекта".to_string(),
                vynx_core::ProjectRef {
                    path: dir.to_string_lossy().into_owned(),
                    name: "demo".to_string(),
                },
                None,
                Vec::new(),
            )),
            exec_error: Some("preflight failed".to_string()),
        });
        assert!(!state.busy);
        assert!(state.active_run_id.is_none());
        assert!(state.status_text.contains("preflight failed"));
    }

    #[test]
    fn trust_badges_match_states() {
        let dir = PathBuf::from("C:/vynx-demo-trust");
        for (trust, can_grant) in [
            (TrustState::NotRequired, false),
            (TrustState::Untrusted, true),
        ] {
            let mut state = StudioViewState::from_bundle(
                dir.clone(),
                dir.join("trust.json"),
                None,
                (ProjectConfig::default(), BTreeMap::new(), None, trust),
            );
            assert_eq!(state.trust_badge().can_grant, can_grant);
            let change = vynx_app::TrustChange {
                state: TrustState::NotRequired,
                message: "ОК".to_string(),
                removed: false,
            };
            state.apply_event(&AppEvent::TrustUpdated {
                project: dir.clone(),
                outcome: Ok(change),
            });
            assert_eq!(
                state.trust_badge().label,
                "Доверие не требуется (безопасные права)"
            );
        }
    }
}
