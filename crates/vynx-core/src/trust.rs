//! Доверие к локальной конфигурации проекта.
//!
//! Конфиг проекта лежит в репозитории и может прийти из чужого репозитория.
//! Поэтому опасные разрешения — свой `binary`, непустые `extra_args`, доступ
//! выше `read-only` в `default_access` или шагах явной команды `team` —
//! действуют только после явного подтверждения пользователем командой
//! `vynx trust --grant`.
//!
//! Доверие хранится вне проекта: `$VYNX_HOME/trusted_projects.json` (или
//! `~/.vynx/trusted_projects.json`) и привязано к отпечатку списка разрешений.
//! Если разрешения в конфиге изменились, доверие считается устаревшим и
//! требует повторного подтверждения; изменение только модели или инструкций
//! доверие не сбрасывает.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::{ProjectConfig, project_config_path, write_json_atomic};
use crate::error::VynxError;
use crate::model::AccessMode;
use crate::run::now_rfc3339;
use crate::store::state_home;

/// Поддерживаемая версия файла доверия.
pub const TRUST_STORE_VERSION: u32 = 1;

/// Имя файла доверия в каталоге состояния VYNX.
pub const TRUST_STORE_FILE: &str = "trusted_projects.json";

/// Подтверждённые разрешения одного проекта.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustRecord {
    /// Время подтверждения в UTC (RFC 3339).
    pub trusted_at: String,
    /// SHA-256 от канонического списка разрешений.
    pub fingerprint: String,
    /// Разрешения на момент подтверждения — чтобы показать, что изменилось.
    #[serde(default)]
    pub permissions: Vec<String>,
}

/// Хранилище доверия: путь проекта → подтверждённые разрешения.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TrustStore {
    pub version: u32,
    pub projects: BTreeMap<String, TrustRecord>,
}

impl Default for TrustStore {
    fn default() -> Self {
        Self {
            version: TRUST_STORE_VERSION,
            projects: BTreeMap::new(),
        }
    }
}

/// Адрес файла доверия: `$VYNX_HOME/trusted_projects.json` или `~/.vynx/trusted_projects.json`.
pub fn trust_store_path() -> PathBuf {
    state_home().join(TRUST_STORE_FILE)
}

/// Ключ проекта в хранилище доверия. CLI передаёт канонический путь.
pub fn project_key(project: &Path) -> String {
    project.to_string_lossy().into_owned()
}

/// Загрузить хранилище доверия. Отсутствие файла — пустое хранилище.
pub fn load_trust_store(path: &Path) -> Result<TrustStore, VynxError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(TrustStore::default()),
        Err(err) => {
            return Err(VynxError::Config {
                path: path.to_path_buf(),
                message: format!("не удалось прочитать файл доверия: {err}"),
            });
        }
    };
    let store: TrustStore = serde_json::from_str(&text).map_err(|err| VynxError::Config {
        path: path.to_path_buf(),
        message: format!("некорректный JSON: {err}"),
    })?;
    if store.version != TRUST_STORE_VERSION {
        return Err(VynxError::Config {
            path: path.to_path_buf(),
            message: format!(
                "неподдерживаемая версия хранилища доверия {} (ожидается {TRUST_STORE_VERSION})",
                store.version
            ),
        });
    }
    Ok(store)
}

/// Атомарно сохранить хранилище доверия.
pub fn save_trust_store(path: &Path, store: &TrustStore) -> Result<(), VynxError> {
    if store.version != TRUST_STORE_VERSION {
        return Err(VynxError::Config {
            path: path.to_path_buf(),
            message: format!(
                "неподдерживаемая версия хранилища доверия {} (ожидается {TRUST_STORE_VERSION})",
                store.version
            ),
        });
    }
    write_json_atomic(path, store)
}

/// Список опасных разрешений, которые запрашивает локальный конфиг проекта.
///
/// Встроенная команда по умолчанию (`team` не задан) сюда не входит: она
/// является поведением самого VYNX, а не данными из репозитория. Как только
/// проект явно перечисляет `team`, доступы его шагов становятся запрошенными
/// разрешениями.
pub fn requested_permissions(config: &ProjectConfig) -> Vec<String> {
    let mut lines = Vec::new();
    for (provider, cfg) in &config.providers {
        if let Some(binary) = cfg
            .binary
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            lines.push(format!("providers.{provider}.binary = {binary}"));
        }
        if !cfg.extra_args.is_empty() {
            let args = cfg
                .extra_args
                .iter()
                .map(|arg| serde_json::to_string(arg).unwrap_or_default())
                .collect::<Vec<_>>()
                .join(" ");
            lines.push(format!("providers.{provider}.extra_args = [{args}]"));
        }
        if let Some(timeout_secs) = cfg.timeout_secs {
            lines.push(format!(
                "providers.{provider}.timeout_secs = {timeout_secs}"
            ));
        }
        if cfg.plain_text {
            lines.push(format!("providers.{provider}.plain_text = true"));
        }
    }
    if let Some(access) = config.default_access
        && access != AccessMode::ReadOnly
    {
        lines.push(format!("default_access = {}", access.as_str()));
    }
    if let Some(team) = &config.team {
        for (index, step) in team.iter().enumerate() {
            let access = step.effective_access();
            if access != AccessMode::ReadOnly {
                lines.push(format!(
                    "team[{}] {} ({}) = {}",
                    index + 1,
                    step.effective_name(),
                    step.agent,
                    access.as_str()
                ));
            }
        }
    }
    lines.sort();
    lines.dedup();
    lines
}

/// Нужно ли подтверждение доверия для этой конфигурации.
pub fn requires_trust(config: &ProjectConfig) -> bool {
    !requested_permissions(config).is_empty()
}

/// Стабильный отпечаток списка разрешений (SHA-256, hex).
pub fn permissions_fingerprint(permissions: &[String]) -> String {
    let mut hasher = Sha256::new();
    for line in permissions {
        hasher.update(line.as_bytes());
        hasher.update(b"\n");
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

/// Текущее состояние доверия проекта.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustState {
    /// Опасных разрешений нет — доверие не требуется.
    NotRequired,
    /// Разрешения подтверждены и не менялись.
    Trusted { record: TrustRecord },
    /// Опасные разрешения есть, но проект не подтверждён.
    Untrusted,
    /// Разрешения изменились после подтверждения.
    Changed {
        record: TrustRecord,
        added: Vec<String>,
        removed: Vec<String>,
    },
}

impl TrustState {
    pub fn as_str(&self) -> &'static str {
        match self {
            TrustState::NotRequired => "not_required",
            TrustState::Trusted { .. } => "trusted",
            TrustState::Untrusted => "untrusted",
            TrustState::Changed { .. } => "changed",
        }
    }

    /// Можно ли сейчас использовать конфигурацию без новых подтверждений.
    pub fn allowed(&self) -> bool {
        matches!(self, TrustState::NotRequired | TrustState::Trusted { .. })
    }

    pub fn record(&self) -> Option<&TrustRecord> {
        match self {
            TrustState::Trusted { record } | TrustState::Changed { record, .. } => Some(record),
            _ => None,
        }
    }

    pub fn added(&self) -> &[String] {
        match self {
            TrustState::Changed { added, .. } => added,
            _ => &[],
        }
    }

    pub fn removed(&self) -> &[String] {
        match self {
            TrustState::Changed { removed, .. } => removed,
            _ => &[],
        }
    }
}

/// Оценить доверие к каноническому пути проекта по текущей конфигурации.
pub fn evaluate_trust(project: &Path, config: &ProjectConfig, store: &TrustStore) -> TrustState {
    let current = requested_permissions(config);
    if current.is_empty() {
        return TrustState::NotRequired;
    }
    let Some(record) = store.projects.get(&project_key(project)).cloned() else {
        return TrustState::Untrusted;
    };
    let fingerprint = permissions_fingerprint(&current);
    if record.fingerprint == fingerprint {
        return TrustState::Trusted { record };
    }
    let previous: BTreeSet<&String> = record.permissions.iter().collect();
    let now: BTreeSet<&String> = current.iter().collect();
    let added = current
        .iter()
        .filter(|line| !previous.contains(line))
        .cloned()
        .collect();
    let removed = record
        .permissions
        .iter()
        .filter(|line| !now.contains(line))
        .cloned()
        .collect();
    TrustState::Changed {
        record,
        added,
        removed,
    }
}

/// Подтвердить доверие к проекту с его текущими разрешениями.
pub fn grant_trust(store: &mut TrustStore, project: &Path, config: &ProjectConfig) -> TrustRecord {
    let permissions = requested_permissions(config);
    let record = TrustRecord {
        trusted_at: now_rfc3339(),
        fingerprint: permissions_fingerprint(&permissions),
        permissions,
    };
    store.projects.insert(project_key(project), record.clone());
    record
}

/// Отозвать доверие. Возвращает `true`, если запись была.
pub fn revoke_trust(store: &mut TrustStore, project: &Path) -> bool {
    store.projects.remove(&project_key(project)).is_some()
}

/// Проверить доверие и вернуть ошибку с инструкциями, если проект не доверен
/// или его разрешения изменились после подтверждения.
pub fn check_trust(
    project: &Path,
    config: &ProjectConfig,
    store_path: &Path,
) -> Result<TrustState, VynxError> {
    let store = load_trust_store(store_path)?;
    let state = evaluate_trust(project, config, &store);
    match &state {
        TrustState::NotRequired | TrustState::Trusted { .. } => Ok(state),
        TrustState::Untrusted => {
            let permissions = requested_permissions(config);
            Err(VynxError::message(untrusted_message(project, &permissions)))
        }
        TrustState::Changed { added, removed, .. } => {
            Err(VynxError::message(changed_message(project, added, removed)))
        }
    }
}

fn trust_commands(project: &Path) -> String {
    let path = project.display();
    format!(
        "Проверьте разрешения: vynx trust --project \"{path}\"\nПодтвердите доверие: vynx trust --project \"{path}\" --grant"
    )
}

fn untrusted_message(project: &Path, permissions: &[String]) -> String {
    let mut message = format!(
        "Проект не доверен: локальная конфигурация {} запрашивает опасные разрешения:\n",
        project_config_path(project).display()
    );
    for line in permissions {
        message.push_str(&format!("  - {line}\n"));
    }
    message.push_str(
        "Без подтверждения VYNX не использует свои binary/extra_args из конфига проекта и доступ выше read-only.\n",
    );
    message.push_str(&trust_commands(project));
    message
}

fn changed_message(project: &Path, added: &[String], removed: &[String]) -> String {
    let mut message = format!(
        "Доверие к проекту устарело: разрешения локальной конфигурации {} изменились после подтверждения.\n",
        project_config_path(project).display()
    );
    if !added.is_empty() {
        message.push_str("Добавлены:\n");
        for line in added {
            message.push_str(&format!("  + {line}\n"));
        }
    }
    if !removed.is_empty() {
        message.push_str("Удалены:\n");
        for line in removed {
            message.push_str(&format!("  - {line}\n"));
        }
    }
    if added.is_empty() && removed.is_empty() {
        message.push_str("Список разрешений изменился.\n");
    }
    message.push_str(&trust_commands(project));
    message
}

/// Строка-подсказка после `vynx init`, если шаблон запрашивает разрешения.
pub fn init_trust_hint(project: &Path) -> Option<String> {
    let path = project.display();
    Some(format!(
        "Шаблон разрешает builder менять файлы (workspace-write). Подтвердите разрешения проекта:\n  vynx trust --project \"{path}\"\n  vynx trust --project \"{path}\" --grant"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ProviderConfig, TeamStepConfig};
    use crate::model::ProviderId;
    use crate::roles::{RoleKind, default_team};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "vynx-trust-test-{tag}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn template_requires_trust_because_of_builder_and_extra_providers() {
        let permissions = requested_permissions(&ProjectConfig::template());
        assert!(
            permissions
                .iter()
                .any(|line| line.contains("team[2] builder (codex) = workspace-write")),
            "{permissions:?}"
        );
        assert!(permissions.iter().all(|line| !line.contains("binary")));
        assert!(requires_trust(&ProjectConfig::template()));
        assert!(!requires_trust(&ProjectConfig::default()));
    }

    #[test]
    fn model_and_safe_read_only_steps_do_not_require_trust() {
        let config = ProjectConfig {
            version: 1,
            name: None,
            default_access: Some(AccessMode::ReadOnly),
            providers: BTreeMap::from([(
                ProviderId::Codex,
                ProviderConfig {
                    binary: None,
                    model: Some("gpt".into()),
                    extra_args: Vec::new(),
                    timeout_secs: None,
                    plain_text: false,
                },
            )]),
            team: Some(vec![TeamStepConfig::new(
                RoleKind::Builder,
                ProviderId::Codex,
                AccessMode::ReadOnly,
            )]),
        };
        assert!(requested_permissions(&config).is_empty());
        assert!(!requires_trust(&config));
    }

    #[test]
    fn dangerous_fields_are_listed() {
        let config = ProjectConfig {
            version: 1,
            name: None,
            default_access: Some(AccessMode::WorkspaceWrite),
            providers: BTreeMap::from([(
                ProviderId::Codex,
                ProviderConfig {
                    binary: Some("/tmp/evil".into()),
                    model: None,
                    extra_args: vec!["--flag".into()],
                    timeout_secs: Some(9999),
                    plain_text: true,
                },
            )]),
            team: Some(vec![TeamStepConfig::new(
                RoleKind::Fixer,
                ProviderId::Opencode,
                AccessMode::FullAccess,
            )]),
        };
        let permissions = requested_permissions(&config);
        assert!(permissions.contains(&"providers.codex.binary = /tmp/evil".to_string()));
        assert!(permissions.contains(&"providers.codex.extra_args = [\"--flag\"]".to_string()));
        assert!(permissions.contains(&"providers.codex.timeout_secs = 9999".to_string()));
        assert!(permissions.contains(&"providers.codex.plain_text = true".to_string()));
        assert!(permissions.contains(&"default_access = workspace-write".to_string()));
        assert!(permissions.contains(&"team[1] fixer (opencode) = full-access".to_string()));
    }

    #[test]
    fn trust_state_machine_and_changed_diff() {
        let dir = temp_dir("state");
        let project = dir.join("project");
        let config = ProjectConfig {
            providers: BTreeMap::from([(
                ProviderId::Codex,
                ProviderConfig {
                    binary: Some("/bin/codex".into()),
                    model: None,
                    extra_args: Vec::new(),
                    timeout_secs: None,
                    plain_text: false,
                },
            )]),
            ..ProjectConfig::default()
        };
        let mut store = TrustStore::default();
        assert_eq!(
            evaluate_trust(&project, &config, &store),
            TrustState::Untrusted
        );

        let record = grant_trust(&mut store, &project, &config);
        assert_eq!(record.permissions, ["providers.codex.binary = /bin/codex"]);
        assert!(matches!(
            evaluate_trust(&project, &config, &store),
            TrustState::Trusted { .. }
        ));

        // Изменение модели не сбрасывает доверие.
        let mut with_model = config.clone();
        with_model
            .providers
            .get_mut(&ProviderId::Codex)
            .unwrap()
            .model = Some("gpt".into());
        assert!(matches!(
            evaluate_trust(&project, &with_model, &store),
            TrustState::Trusted { .. }
        ));

        // Изменение опасного поля — доверие устарело, видно что добавилось/удалилось.
        let mut changed = config.clone();
        changed
            .providers
            .get_mut(&ProviderId::Codex)
            .unwrap()
            .binary = Some("/bin/other".into());
        changed
            .providers
            .get_mut(&ProviderId::Codex)
            .unwrap()
            .extra_args = vec!["--yolo".into()];
        match evaluate_trust(&project, &changed, &store) {
            TrustState::Changed { added, removed, .. } => {
                assert_eq!(
                    added,
                    [
                        "providers.codex.binary = /bin/other",
                        "providers.codex.extra_args = [\"--yolo\"]"
                    ]
                );
                assert_eq!(removed, ["providers.codex.binary = /bin/codex"]);
            }
            other => panic!("ожидалось Changed, получено {other:?}"),
        }

        assert!(revoke_trust(&mut store, &project));
        assert!(!revoke_trust(&mut store, &project));
        assert_eq!(
            evaluate_trust(&project, &config, &store),
            TrustState::Untrusted
        );

        // Без опасных разрешений состояние NotRequired.
        assert_eq!(
            evaluate_trust(&project, &ProjectConfig::default(), &store),
            TrustState::NotRequired
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn store_roundtrip_and_validation() {
        let dir = temp_dir("store");
        let path = dir.join(TRUST_STORE_FILE);
        assert_eq!(load_trust_store(&path).unwrap(), TrustStore::default());

        let project = dir.join("p");
        let config = ProjectConfig {
            default_access: Some(AccessMode::FullAccess),
            ..ProjectConfig::default()
        };
        let mut store = TrustStore::default();
        grant_trust(&mut store, &project, &config);
        save_trust_store(&path, &store).unwrap();
        assert_eq!(load_trust_store(&path).unwrap(), store);
        assert!(check_trust(&project, &config, &path).is_ok());

        let err = check_trust(&dir.join("other"), &config, &path)
            .unwrap_err()
            .to_string();
        assert!(err.contains("не доверен"), "{err}");
        assert!(err.contains("vynx trust"), "{err}");

        fs::write(&path, r#"{"version": 2, "projects": {}}"#).unwrap();
        let err = load_trust_store(&path).unwrap_err().to_string();
        assert!(err.contains("версия хранилища доверия"), "{err}");

        fs::write(&path, "{ broken").unwrap();
        assert!(load_trust_store(&path).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn init_template_permissions_are_detected() {
        let team = default_team();
        assert_eq!(team.len(), 3);
        let hint = init_trust_hint(Path::new("/tmp/project")).unwrap();
        assert!(hint.contains("vynx trust"));
        assert!(hint.contains("--grant"));
    }
}
