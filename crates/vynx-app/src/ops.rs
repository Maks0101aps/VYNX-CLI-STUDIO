//! Доменные операции с конфигурацией, доверием, историей и worktree.
//!
//! Функции синхронные и быстрые (локальные JSON/git), не зависят от каналов —
//! их вызывают и синхронные модели UI (TUI), и асинхронный `Controller` (Studio).
use std::collections::BTreeMap;
use std::path::Path;

use vynx_core::config::{
    ProjectConfig, ProviderConfig, global_config_path, load_global_config, load_project_config,
    project_config_path, resolved_providers, save_project_config,
};
use vynx_core::trust::{self, TrustState, TrustStore};
use vynx_core::worktree::{self, PruneReport};
use vynx_core::{ProviderId, RunRecord, RunStore, VynxError};

use crate::types::{SavedConfig, TrustChange};

/// Загруженный снимок проекта: конфиг, сведённые провайдеры, сырые байты файла конфига и состояние доверия.
pub type ProjectBundle = (
    ProjectConfig,
    BTreeMap<ProviderId, ProviderConfig>,
    Option<Vec<u8>>,
    TrustState,
);

/// Загрузить конфиг проекта, свести с глобальным и оценить доверие.
pub fn load_project_bundle(
    project: &Path,
    trust_store_path: &Path,
) -> Result<ProjectBundle, VynxError> {
    let project_cfg = load_project_config(project)?;
    let config_original = std::fs::read(project_config_path(project)).ok();
    let global = load_global_config(&global_config_path())?;
    let configs = resolved_providers(&project_cfg, &global);
    let store = trust::load_trust_store(trust_store_path).unwrap_or_else(|_| TrustStore::default());
    let trust_state = trust::evaluate_trust(project, &project_cfg, &store);
    Ok((project_cfg, configs, config_original, trust_state))
}

/// Оценить доверие проекту по хранилищу доверия (битый/пустой файл не паникует).
pub fn evaluate_trust_at(
    project: &Path,
    config: &ProjectConfig,
    trust_store_path: &Path,
) -> TrustState {
    let store = trust::load_trust_store(trust_store_path).unwrap_or_else(|_| TrustStore::default());
    trust::evaluate_trust(project, config, &store)
}

/// Проверить, разрешён ли запуск агентов в проекте по правилам доверия.
pub fn ensure_trusted(
    project: &Path,
    config: &ProjectConfig,
    trust_store_path: &Path,
) -> Result<(), String> {
    let store = trust::load_trust_store(trust_store_path).map_err(|e| e.to_string())?;
    let state = trust::evaluate_trust(project, config, &store);
    if state.allowed() {
        Ok(())
    } else {
        Err(format!(
            "Проект не подтверждён ({}). Проверьте разрешения в разделе «Доверие проекту» и подтвердите доступ.",
            state.as_str()
        ))
    }
}

/// Выдать доверие текущим разрешениям проекта и сохранить хранилище.
pub fn grant_trust(
    trust_store_path: &Path,
    project: &Path,
    config: &ProjectConfig,
) -> Result<TrustChange, VynxError> {
    let mut store = trust::load_trust_store(trust_store_path)?;
    trust::grant_trust(&mut store, project, config);
    trust::save_trust_store(trust_store_path, &store)?;
    let state = trust::evaluate_trust(project, config, &store);
    Ok(TrustChange {
        state,
        message: "Доверие к проекту подтверждено".to_string(),
        removed: false,
    })
}

/// Отозвать доверие проекта. `removed` в результате показывает, было ли оно выдано ранее.
pub fn revoke_trust(
    trust_store_path: &Path,
    project: &Path,
    config: &ProjectConfig,
) -> Result<TrustChange, VynxError> {
    let mut store = trust::load_trust_store(trust_store_path)?;
    let removed = trust::revoke_trust(&mut store, project);
    if removed {
        trust::save_trust_store(trust_store_path, &store)?;
    }
    let state = trust::evaluate_trust(project, config, &store);
    let message = if removed {
        "Доверие отозвано"
    } else {
        "Проект не был в списке доверенных"
    }
    .to_string();
    Ok(TrustChange {
        state,
        message,
        removed,
    })
}

/// Сохранить `.vynx/config.json`, если с момента чтения его никто не менял снаружи.
///
/// Доверие пересчитывается по явному пути `trust_store_path` (не глобальному env).
/// Возвращает человекочитаемое сообщение ошибки на русском (для тоста UI).
pub fn save_project_config_checked(
    project: &Path,
    config: &ProjectConfig,
    expected_original: Option<Vec<u8>>,
    trust_store_path: &Path,
) -> Result<SavedConfig, String> {
    let file = project_config_path(project);
    let current_bytes = std::fs::read(&file).ok();
    if current_bytes != expected_original {
        return Err(
            "Файл .vynx/config.json изменился извне. Смените проект на него и обратно, чтобы перечитать."
                .to_string(),
        );
    }
    save_project_config(project, config).map_err(|err| format!("Ошибка сохранения: {err}"))?;
    let original = std::fs::read(&file).ok();
    let global = load_global_config(&global_config_path())
        .map_err(|err| format!("Не удалось прочитать глобальный конфиг: {err}"))?;
    let configs = resolved_providers(config, &global);
    let trust_state = evaluate_trust_at(project, config, trust_store_path);
    Ok(SavedConfig {
        config: config.clone(),
        original,
        configs,
        trust_state,
    })
}

/// Список последних запусков (сначала новые); при `project = Some(p)` — только проекта `p`.
pub fn list_history(
    store: &RunStore,
    project: Option<&Path>,
    limit: usize,
) -> Result<Vec<RunRecord>, VynxError> {
    let mut records = store.list()?;
    if let Some(project) = project {
        let path = project.to_string_lossy().into_owned();
        records.retain(|r| r.project.path == path);
    }
    records.truncate(limit);
    Ok(records)
}

/// Удалить осиротевшие worktree и временные ветки.
pub fn prune_worktrees(store: &RunStore) -> Result<PruneReport, VynxError> {
    worktree::prune_orphans(store, &worktree::worktrees_root(), None)
}

/// Тихий вариант очистки после изолированного запуска (ошибки не роняют завершение).
pub fn prune_worktrees_quietly(store: &RunStore) {
    let _ = prune_worktrees(store);
}

/// Быстрая проверка: нужен ли путь помощника из `helpers` (используется в тестах).
#[cfg(test)]
mod tests {
    use super::*;
    use crate::helpers;

    #[test]
    fn helpers_and_ops_smoke() {
        assert_eq!(
            helpers::project_name(Path::new("/tmp/demo"), &ProjectConfig::default()),
            "demo"
        );
        assert_eq!(helpers::log_slug("планировщик!"), "планировщик");
        assert_eq!(helpers::log_slug("!!!"), "step");
    }

    #[test]
    fn config_save_detects_external_conflict_and_trust_cycle() {
        let root = std::env::temp_dir().join(format!("vynx-app-ops-{}", vynx_core::new_run_id()));
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let trust_path = root.join("trusted_projects.json");

        let bundle = load_project_bundle(&project, &trust_path).unwrap();
        let (mut cfg, _, original, _) = bundle;
        cfg.default_access = Some(vynx_core::AccessMode::WorkspaceWrite);
        assert!(ensure_trusted(&project, &cfg, &trust_path).is_err());

        save_project_config_checked(&project, &cfg, original, &trust_path).unwrap();
        assert!(ensure_trusted(&project, &cfg, &trust_path).is_err());

        let change = grant_trust(&trust_path, &project, &cfg).unwrap();
        assert!(change.state.allowed());
        assert!(ensure_trusted(&project, &cfg, &trust_path).is_ok());

        // Внешнее изменение файла блокирует сохранение.
        std::fs::write(project_config_path(&project), b"{\"version\":1}").unwrap();
        let current = std::fs::read(project_config_path(&project)).ok();
        assert!(save_project_config_checked(&project, &cfg, None, &trust_path).is_err());
        assert!(save_project_config_checked(&project, &cfg, current, &trust_path).is_ok());

        let revoked = revoke_trust(&trust_path, &project, &cfg).unwrap();
        assert!(revoked.removed);
        assert!(!revoke_trust(&trust_path, &project, &cfg).unwrap().removed);
        std::fs::remove_dir_all(root).unwrap();
    }
}
