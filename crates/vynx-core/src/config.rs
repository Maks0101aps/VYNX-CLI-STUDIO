use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::VynxError;
use crate::model::{AccessMode, ProviderId};
use crate::roles::{RoleKind, default_access_for_role, default_team};

/// Настройки одного CLI-агента.
///
/// `binary` — путь или имя команды (по умолчанию `codex` / `gemini` / `opencode`).
/// `model` — необязательная модель, передаётся в родном формате CLI.
/// `extra_args` — дополнительные аргументы, которые добавляются в конец
/// командной строки агента (например, флаги выбора профиля).
/// `plain_text` — явный режим совместимости: разрешить принимать обычный
/// текст stdout как итоговый ответ, если CLI не дал структурированного ответа.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderConfig {
    pub binary: Option<String>,
    pub model: Option<String>,
    pub extra_args: Vec<String>,
    /// Лимит времени на один шаг агента в секундах; если не задан —
    /// используется значение по умолчанию (10 минут).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    /// Режим совместимости для CLI со старым/текстовым выводом: если
    /// структурированного ответа нет, принять stdout как обычный текст.
    /// По умолчанию `false`: такой ответ считается `invalid_response`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub plain_text: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl ProviderConfig {
    /// Настройки проекта важнее глобальных; пустой `extra_args` у проекта
    /// означает «взять глобальные».
    pub fn merge(
        global: Option<&ProviderConfig>,
        project: Option<&ProviderConfig>,
    ) -> ProviderConfig {
        let binary = project
            .and_then(|cfg| cfg.binary.clone())
            .or_else(|| global.and_then(|cfg| cfg.binary.clone()));
        let model = project
            .and_then(|cfg| cfg.model.clone())
            .or_else(|| global.and_then(|cfg| cfg.model.clone()));
        let extra_args = match project {
            Some(cfg) if !cfg.extra_args.is_empty() => cfg.extra_args.clone(),
            _ => global.map(|cfg| cfg.extra_args.clone()).unwrap_or_default(),
        };
        let timeout_secs = project
            .and_then(|cfg| cfg.timeout_secs)
            .or_else(|| global.and_then(|cfg| cfg.timeout_secs));
        // Режим совместимости — ослабление строгой проверки; включается,
        // если его запросил проект или глобальный конфиг.
        let plain_text = project.map(|cfg| cfg.plain_text).unwrap_or(false)
            || global.map(|cfg| cfg.plain_text).unwrap_or(false);
        ProviderConfig {
            binary,
            model,
            extra_args,
            timeout_secs,
            plain_text,
        }
    }
}

/// Глобальные настройки: `~/.vynx/config.json` (или `$VYNX_HOME/config.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GlobalConfig {
    pub providers: BTreeMap<ProviderId, ProviderConfig>,
}

/// Один шаг команды ролей в `.vynx/config.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamStepConfig {
    /// Тип роли: planner, builder, reviewer, fixer или custom.
    pub role: RoleKind,
    /// Своё имя для роли `custom` (для остальных ролей необязательно).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub agent: ProviderId,
    /// Режим доступа; если не указан — безопасное значение по умолчанию для роли.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<AccessMode>,
    /// Своя инструкция для роли. Для `custom` обязательна.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
}

impl TeamStepConfig {
    pub fn new(role: RoleKind, agent: ProviderId, access: AccessMode) -> Self {
        Self {
            role,
            name: None,
            agent,
            access: Some(access),
            instructions: None,
        }
    }

    /// Имя шага для истории и вывода.
    pub fn effective_name(&self) -> String {
        match self.role {
            RoleKind::Custom => self
                .name
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .unwrap_or("custom")
                .to_string(),
            other => other.as_str().to_string(),
        }
    }

    pub fn effective_access(&self) -> AccessMode {
        self.access
            .unwrap_or_else(|| default_access_for_role(self.role))
    }
}

/// Настройки проекта: `<проект>/.vynx/config.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectConfig {
    pub version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Режим доступа для `vynx run`, если не передан `--access`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_access: Option<AccessMode>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub providers: BTreeMap<ProviderId, ProviderConfig>,
    /// Порядок шагов команды. `None` — команда по умолчанию (planner → builder → reviewer).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team: Option<Vec<TeamStepConfig>>,
}

impl Default for ProjectConfig {
    fn default() -> Self {
        Self {
            version: 1,
            name: None,
            default_access: None,
            providers: BTreeMap::new(),
            team: None,
        }
    }
}

impl ProjectConfig {
    /// Шаблон, который создаёт `vynx init`.
    pub fn template() -> Self {
        let providers = ProviderId::ALL
            .into_iter()
            .map(|provider| (provider, ProviderConfig::default()))
            .collect();
        Self {
            version: 1,
            name: None,
            default_access: Some(AccessMode::ReadOnly),
            providers,
            team: Some(default_team()),
        }
    }

    /// Проверка смысловых ограничений конфигурации.
    pub fn validate(&self, path: &Path) -> Result<(), VynxError> {
        let fail = |message: String| VynxError::Config {
            path: path.to_path_buf(),
            message,
        };

        if self.version != 1 {
            return Err(fail(format!(
                "неподдерживаемая версия конфигурации {} (ожидается 1)",
                self.version
            )));
        }
        if let Some(name) = &self.name
            && name.trim().is_empty()
        {
            return Err(fail("поле `name` не может быть пустым".into()));
        }
        for (provider, cfg) in &self.providers {
            if let Some(binary) = &cfg.binary
                && binary.trim().is_empty()
            {
                return Err(fail(format!(
                    "providers.{provider}.binary не может быть пустым"
                )));
            }
            if let Some(model) = &cfg.model
                && model.trim().is_empty()
            {
                return Err(fail(format!(
                    "providers.{provider}.model не может быть пустым"
                )));
            }
            if cfg.timeout_secs == Some(0) {
                return Err(fail(format!(
                    "providers.{provider}.timeout_secs должен быть больше 0 секунд"
                )));
            }
        }
        if let Some(team) = &self.team {
            if team.is_empty() {
                return Err(fail(
                    "команда `team` пуста: добавьте хотя бы один шаг или удалите поле `team`, чтобы использовать команду по умолчанию".into(),
                ));
            }
            for (index, step) in team.iter().enumerate() {
                let number = index + 1;
                if step.role == RoleKind::Custom {
                    match step.instructions.as_deref().map(str::trim) {
                        Some(text) if !text.is_empty() => {}
                        _ => {
                            return Err(fail(format!(
                                "шаг {number} (custom): поле `instructions` обязательно и не может быть пустым"
                            )));
                        }
                    }
                }
                if let Some(text) = &step.instructions
                    && text.trim().is_empty()
                {
                    return Err(fail(format!(
                        "шаг {number} ({}): поле `instructions` не может быть пустым",
                        step.effective_name()
                    )));
                }
                if let Some(name) = &step.name
                    && name.trim().is_empty()
                {
                    return Err(fail(format!(
                        "шаг {number}: поле `name` не может быть пустым"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Итоговая команда: из конфига проекта или встроенная по умолчанию.
    pub fn effective_team(&self) -> Vec<TeamStepConfig> {
        self.team.clone().unwrap_or_else(default_team)
    }
}

/// Адрес глобального конфига: `$VYNX_HOME/config.json` или `~/.vynx/config.json`.
pub fn global_config_path() -> PathBuf {
    crate::store::state_home().join("config.json")
}

/// Адрес конфига проекта.
pub fn project_config_path(project: &Path) -> PathBuf {
    project.join(".vynx").join("config.json")
}

/// Загрузка глобального конфига. Отсутствие файла — это пустые настройки.
pub fn load_global_config(path: &Path) -> Result<GlobalConfig, VynxError> {
    match fs::read_to_string(path) {
        Ok(text) => {
            let config: GlobalConfig =
                serde_json::from_str(&text).map_err(|err| VynxError::Config {
                    path: path.to_path_buf(),
                    message: format!("некорректный JSON: {err}"),
                })?;
            for (provider, cfg) in &config.providers {
                if cfg.binary.as_deref().is_some_and(|b| b.trim().is_empty()) {
                    return Err(VynxError::Config {
                        path: path.to_path_buf(),
                        message: format!("providers.{provider}.binary не может быть пустым"),
                    });
                }
                if cfg.model.as_deref().is_some_and(|m| m.trim().is_empty()) {
                    return Err(VynxError::Config {
                        path: path.to_path_buf(),
                        message: format!("providers.{provider}.model не может быть пустым"),
                    });
                }
                if cfg.timeout_secs == Some(0) {
                    return Err(VynxError::Config {
                        path: path.to_path_buf(),
                        message: format!(
                            "providers.{provider}.timeout_secs должен быть больше 0 секунд"
                        ),
                    });
                }
            }
            Ok(config)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(GlobalConfig::default()),
        Err(err) => Err(VynxError::Config {
            path: path.to_path_buf(),
            message: format!("не удалось прочитать файл: {err}"),
        }),
    }
}

/// Загрузка конфига проекта. Отсутствие файла — настройки по умолчанию.
pub fn load_project_config(project: &Path) -> Result<ProjectConfig, VynxError> {
    let path = project_config_path(project);
    match fs::read_to_string(&path) {
        Ok(text) => {
            let config: ProjectConfig =
                serde_json::from_str(&text).map_err(|err| VynxError::Config {
                    path: path.clone(),
                    message: format!("некорректный JSON: {err}"),
                })?;
            config.validate(&path)?;
            Ok(config)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(ProjectConfig::default()),
        Err(err) => Err(VynxError::Config {
            path,
            message: format!("не удалось прочитать файл: {err}"),
        }),
    }
}

/// Атомарная запись JSON-файла (через временный файл рядом).
pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), VynxError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut data = serde_json::to_vec_pretty(value)?;
    data.push(b'\n');
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, &data)?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

/// Сохранить конфиг проекта (используется `vynx init`).
pub fn save_project_config(project: &Path, config: &ProjectConfig) -> Result<(), VynxError> {
    let path = project_config_path(project);
    config.validate(&path)?;
    write_json_atomic(&path, config)
}

/// Свести глобальные и проектные настройки для каждого провайдера.
pub fn resolved_providers(
    project: &ProjectConfig,
    global: &GlobalConfig,
) -> BTreeMap<ProviderId, ProviderConfig> {
    ProviderId::ALL
        .into_iter()
        .map(|provider| {
            let merged = ProviderConfig::merge(
                global.providers.get(&provider),
                project.providers.get(&provider),
            );
            (provider, merged)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::roles::RoleKind;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "vynx-core-test-{tag}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn merge_prefers_project_values() {
        let global = ProviderConfig {
            binary: Some("/global/codex".into()),
            model: Some("global-model".into()),
            extra_args: vec!["--global".into()],
            timeout_secs: Some(120),
            plain_text: true,
        };
        let project = ProviderConfig {
            binary: None,
            model: Some("project-model".into()),
            extra_args: vec![],
            timeout_secs: None,
            plain_text: false,
        };
        let merged = ProviderConfig::merge(Some(&global), Some(&project));
        assert_eq!(merged.binary.as_deref(), Some("/global/codex"));
        assert_eq!(merged.model.as_deref(), Some("project-model"));
        assert_eq!(merged.extra_args, vec!["--global".to_string()]);
        assert_eq!(merged.timeout_secs, Some(120));
        assert!(merged.plain_text);

        let project_with_args = ProviderConfig {
            binary: Some("/project/codex".into()),
            model: None,
            extra_args: vec!["--project".into()],
            timeout_secs: Some(30),
            plain_text: true,
        };
        let merged = ProviderConfig::merge(Some(&global), Some(&project_with_args));
        assert_eq!(merged.binary.as_deref(), Some("/project/codex"));
        assert_eq!(merged.model.as_deref(), Some("global-model"));
        assert_eq!(merged.extra_args, vec!["--project".to_string()]);
        assert_eq!(merged.timeout_secs, Some(30));
        assert!(merged.plain_text);

        // Без режима совместимости в обоих конфигах он выключен.
        let merged = ProviderConfig::merge(None, None);
        assert!(!merged.plain_text);
    }

    #[test]
    fn template_is_valid_and_has_default_chain() {
        let dir = temp_dir("template");
        let template = ProjectConfig::template();
        template.validate(&project_config_path(&dir)).unwrap();
        let json = serde_json::to_value(&template).unwrap();
        assert_eq!(json["version"], 1);
        assert_eq!(json["default_access"], "read-only");
        assert_eq!(json["team"][0]["role"], "planner");
        assert_eq!(json["team"][0]["agent"], "gemini");
        assert_eq!(json["team"][0]["access"], "read-only");
        assert_eq!(json["team"][1]["role"], "builder");
        assert_eq!(json["team"][1]["agent"], "codex");
        assert_eq!(json["team"][1]["access"], "workspace-write");
        assert_eq!(json["team"][2]["role"], "reviewer");
        assert_eq!(json["team"][2]["agent"], "opencode");
        assert_eq!(json["team"][2]["access"], "read-only");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn load_missing_project_config_is_default() {
        let dir = temp_dir("missing");
        let cfg = load_project_config(&dir).unwrap();
        assert_eq!(cfg, ProjectConfig::default());
        assert_eq!(cfg.effective_team(), default_team());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn save_and_load_project_config_roundtrip() {
        let dir = temp_dir("roundtrip");
        let cfg = ProjectConfig::template();
        save_project_config(&dir, &cfg).unwrap();
        let loaded = load_project_config(&dir).unwrap();
        assert_eq!(loaded, cfg);
        assert!(project_config_path(&dir).exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_configs_are_rejected_with_clear_errors() {
        let dir = temp_dir("invalid");
        let path = project_config_path(&dir);

        let cfg = ProjectConfig {
            team: Some(vec![]),
            ..Default::default()
        };
        let err = cfg.validate(&path).unwrap_err().to_string();
        assert!(err.contains("team"), "{err}");

        let cfg = ProjectConfig {
            team: Some(vec![TeamStepConfig {
                role: RoleKind::Custom,
                name: Some("security".into()),
                agent: ProviderId::Opencode,
                access: None,
                instructions: None,
            }]),
            ..Default::default()
        };
        let err = cfg.validate(&path).unwrap_err().to_string();
        assert!(err.contains("instructions"), "{err}");

        let cfg = ProjectConfig {
            version: 2,
            ..Default::default()
        };
        let err = cfg.validate(&path).unwrap_err().to_string();
        assert!(err.contains("версия"), "{err}");

        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"version": 1, "team": [{"role":"planner","agent":"codex","access":"read-only"}]}"#,
        )
        .unwrap();
        // Неизвестное поле должно ловиться, а не игнорироваться молча.
        fs::write(
            &path,
            r#"{"version": 1, "team": [{"role":"planner","agent":"codex","acces":"read-only"}]}"#,
        )
        .unwrap();
        let err = load_project_config(&dir).unwrap_err().to_string();
        assert!(err.contains("acces"), "{err}");

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn custom_role_access_defaults_to_read_only() {
        let step = TeamStepConfig {
            role: RoleKind::Custom,
            name: Some("Аудитор".into()),
            agent: ProviderId::Codex,
            access: None,
            instructions: Some("Проверь зависимости".into()),
        };
        assert_eq!(step.effective_access(), AccessMode::ReadOnly);
        assert_eq!(step.effective_name(), "Аудитор");
    }
}
