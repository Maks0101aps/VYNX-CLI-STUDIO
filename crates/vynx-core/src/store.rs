use std::env;
use std::path::{Path, PathBuf};

use chrono::Utc;
use uuid::Uuid;

use crate::config::write_json_atomic;
use crate::error::VynxError;
use crate::run::RunRecord;

/// User home directory without external dependencies.
pub fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        env::var_os("USERPROFILE")
            .or_else(|| env::var_os("HOME"))
            .map(PathBuf::from)
    }
    #[cfg(not(windows))]
    {
        env::var_os("HOME").map(PathBuf::from)
    }
}

/// VYNX state root: `$VYNX_HOME` or `~/.vynx`.
///
/// Stores global config and run history. `VYNX_HOME` is useful for tests and
/// portable installations.
pub fn state_home() -> PathBuf {
    if let Some(value) = env::var_os("VYNX_HOME")
        && !value.is_empty()
    {
        return PathBuf::from(value);
    }
    home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".vynx")
}

/// Run history directory: `<state_home>/history`.
pub fn history_dir() -> PathBuf {
    state_home().join("history")
}

/// New run ID: `YYYYMMDD-HHMMSS-xxxxxx` in UTC.
pub fn new_run_id() -> String {
    let suffix = Uuid::new_v4().simple().to_string();
    format!("{}-{}", Utc::now().format("%Y%m%d-%H%M%S"), &suffix[..6])
}

/// Validate run ID so it cannot escape the history directory.
pub fn validate_run_id(id: &str) -> Result<(), VynxError> {
    let valid = !id.is_empty()
        && id.len() <= 80
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_');
    if valid {
        Ok(())
    } else {
        Err(VynxError::InvalidRunId { id: id.to_string() })
    }
}

/// Run store: one directory per run containing `run.json` and logs.
#[derive(Debug, Clone)]
pub struct RunStore {
    root: PathBuf,
}

impl RunStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Store in `~/.vynx/history` (respecting `VYNX_HOME`).
    pub fn from_env() -> Self {
        Self::new(history_dir())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn run_dir(&self, id: &str) -> PathBuf {
        self.root.join(id)
    }

    /// Create the run directory and save the initial record.
    pub fn create(&self, record: &RunRecord) -> Result<(), VynxError> {
        validate_run_id(&record.id)?;
        std::fs::create_dir_all(self.run_dir(&record.id))?;
        self.save(record)
    }

    /// Atomically overwrite `run.json`.
    pub fn save(&self, record: &RunRecord) -> Result<(), VynxError> {
        validate_run_id(&record.id)?;
        let dir = self.run_dir(&record.id);
        std::fs::create_dir_all(&dir)?;
        let mut saved = record.clone();
        saved.task = redact(&saved.task);
        saved.error = saved.error.as_deref().map(redact);
        for step in &mut saved.steps {
            step.prompt = redact(&step.prompt);
            step.error = step.error.as_deref().map(redact);
            step.final_response = step.final_response.as_deref().map(redact);
        }
        write_json_atomic(&dir.join("run.json"), &saved)
    }

    pub fn load(&self, id: &str) -> Result<RunRecord, VynxError> {
        validate_run_id(id)?;
        let path = self.run_dir(id).join("run.json");
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).map_err(|err| VynxError::Config {
                path,
                message: format!("corrupted run record: {err}"),
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Err(VynxError::RunNotFound { id: id.to_string() })
            }
            Err(err) => Err(VynxError::Config {
                path,
                message: format!("failed to read run record: {err}"),
            }),
        }
    }

    /// Delete a saved run directory and its logs by ID.
    pub fn delete(&self, id: &str) -> Result<(), VynxError> {
        validate_run_id(id)?;
        let dir = self.run_dir(id);
        if !dir.is_dir() {
            return Err(VynxError::RunNotFound { id: id.to_string() });
        }
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    /// Keep the `keep` newest runs and delete older run directories, returning deleted IDs.
    pub fn prune(&self, keep: usize) -> Result<Vec<String>, VynxError> {
        let records = self.list()?;
        let mut deleted = Vec::new();
        for record in records.into_iter().skip(keep) {
            self.delete(&record.id)?;
            deleted.push(record.id);
        }
        Ok(deleted)
    }

    /// All runs, newest first. Corrupted directories are skipped so a single
    /// broken record does not break the entire history.
    pub fn list(&self) -> Result<Vec<RunRecord>, VynxError> {
        let entries = match std::fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err.into()),
        };
        let mut records = Vec::new();
        for entry in entries.flatten() {
            if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let Some(id) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if let Ok(record) = self.load(&id) {
                records.push(record);
            }
        }
        records.sort_by(|a, b| {
            b.started_at
                .cmp(&a.started_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        Ok(records)
    }
}

/// Best-effort masking of common credential lines in persisted text.
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut private = false;
    for line in text.split_inclusive('\n') {
        let lower = line.to_ascii_lowercase();
        private |= lower.contains("-----begin") && lower.contains("private key");
        if private
            || [
                "bearer ",
                "sk-proj-",
                "ghp_",
                "github_pat_",
                "api_key=",
                "api_key\"",
                "access_token",
                "refresh_token",
                "password=",
                "token=",
                "authorization:",
                "x-api-key:",
                "aiza",
            ]
            .iter()
            .any(|key| lower.contains(*key))
        {
            out.push_str("[REDACTED]");
            if line.ends_with('\n') {
                out.push('\n');
            }
        } else {
            out.push_str(line);
        }
        if lower.contains("-----end") && lower.contains("private key") {
            private = false;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ProviderId, RunKind, RunStatus};
    use crate::run::{ProjectRef, StepRecord};

    fn temp_store(tag: &str) -> RunStore {
        let dir =
            std::env::temp_dir().join(format!("vynx-store-test-{tag}-{}", Uuid::new_v4().simple()));
        RunStore::new(dir)
    }

    fn sample_record(id: &str, started_at: &str) -> RunRecord {
        let mut record = RunRecord::new_pending(
            id.to_string(),
            RunKind::Single,
            "task".into(),
            ProjectRef {
                name: "demo".into(),
                path: "/tmp/demo".into(),
            },
            Some("main".into()),
            vec![],
        );
        record.started_at = started_at.to_string();
        record.status = RunStatus::Succeeded;
        record.finished_at = Some(started_at.to_string());
        record
    }

    #[test]
    fn create_load_list_and_sort() {
        let store = temp_store("crud");
        let older = sample_record("20260101-000000-aaaaaa", "2026-01-01T00:00:00.000Z");
        let newer = sample_record("20260102-000000-bbbbbb", "2026-01-02T00:00:00.000Z");
        store.create(&older).unwrap();
        store.save(&newer).unwrap();

        // A junk directory without run.json does not break listing.
        std::fs::create_dir_all(store.root().join("broken")).unwrap();

        let loaded = store.load(&older.id).unwrap();
        assert_eq!(loaded.task, "task");
        assert_eq!(loaded.status, RunStatus::Succeeded);

        let list = store.list().unwrap();
        let ids: Vec<&str> = list.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, [newer.id.as_str(), older.id.as_str()]);

        std::fs::remove_dir_all(store.root()).unwrap();
    }

    #[test]
    fn missing_run_and_traversal_ids_are_errors() {
        let store = temp_store("errors");
        assert!(matches!(
            store.load("20260101-000000-aaaaaa"),
            Err(VynxError::RunNotFound { .. })
        ));
        assert!(matches!(
            store.load("../escape"),
            Err(VynxError::InvalidRunId { .. })
        ));
        assert!(matches!(
            store.load("a/b"),
            Err(VynxError::InvalidRunId { .. })
        ));
        assert!(matches!(
            store.load(""),
            Err(VynxError::InvalidRunId { .. })
        ));
        assert!(store.list().unwrap().is_empty());
    }

    #[test]
    fn missing_save_keeps_step_fields_serializable() {
        let store = temp_store("fields");
        let mut record = sample_record("run-1", "2026-01-01T00:00:00.000Z");
        let step = StepRecord::new_pending(
            1,
            "planner",
            ProviderId::Antigravity,
            crate::model::AccessMode::ReadOnly,
            None,
        );
        record.steps.push(step);
        store.save(&record).unwrap();
        let value: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(store.run_dir("run-1").join("run.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(value["steps"][0]["status"], "pending");
        assert_eq!(value["steps"][0]["role"], "planner");
        assert!(value["steps"][0].get("final_response").is_none());
        std::fs::remove_dir_all(store.root()).unwrap();
    }

    #[test]
    fn run_id_is_url_safe() {
        let id = new_run_id();
        validate_run_id(&id).unwrap();
        assert_eq!(id.len(), 15 + 1 + 6);
    }

    #[test]
    fn delete_removes_run_and_rejects_invalid_or_missing_ids() {
        let store = temp_store("delete");
        let record = sample_record("run-del-1", "2026-01-01T00:00:00.000Z");
        store.create(&record).unwrap();
        assert!(store.load("run-del-1").is_ok());

        store.delete("run-del-1").unwrap();
        assert!(matches!(
            store.load("run-del-1"),
            Err(VynxError::RunNotFound { .. })
        ));
        assert!(matches!(
            store.delete("run-del-1"),
            Err(VynxError::RunNotFound { .. })
        ));
        assert!(matches!(
            store.delete("../escape"),
            Err(VynxError::InvalidRunId { .. })
        ));
        std::fs::remove_dir_all(store.root()).unwrap();
    }

    #[test]
    fn prune_keeps_newest_runs_and_deletes_older() {
        let store = temp_store("prune");
        store
            .create(&sample_record("run-1", "2026-01-01T00:00:00.000Z"))
            .unwrap();
        store
            .create(&sample_record("run-2", "2026-01-02T00:00:00.000Z"))
            .unwrap();
        store
            .create(&sample_record("run-3", "2026-01-03T00:00:00.000Z"))
            .unwrap();

        let deleted = store.prune(1).unwrap();
        assert_eq!(deleted, vec!["run-2".to_string(), "run-1".to_string()]);
        let remaining = store.list().unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "run-3");
        std::fs::remove_dir_all(store.root()).unwrap();
    }
}
