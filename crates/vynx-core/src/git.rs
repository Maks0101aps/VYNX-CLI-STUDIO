use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::run::FileChange;

/// Snapshot of a git working tree at a point in time.
#[derive(Debug, Clone, Default)]
pub struct GitSnapshot {
    /// Whether `git status` succeeded in the project directory.
    pub is_repo: bool,
    pub fingerprints: BTreeMap<String, [u8; 32]>,
    /// Current branch; short commit hash for detached HEAD.
    pub branch: Option<String>,
    /// path → status code from `git status --porcelain` (e.g., `M`, `??`, `R`).
    pub entries: BTreeMap<String, String>,
    /// Diagnostic message if git is unavailable or the directory is not a repository.
    pub error: Option<String>,
}

fn fingerprint_dirty(project: &Path, snapshot: &mut GitSnapshot) {
    use sha2::{Digest, Sha256};
    let Ok(root) = Command::new("git")
        .arg("-C")
        .arg(project)
        .args(["rev-parse", "--show-toplevel"])
        .output()
    else {
        return;
    };
    if !root.status.success() {
        return;
    }
    let Ok(root) = std::str::from_utf8(&root.stdout) else {
        return;
    };
    let root = Path::new(root.trim_end_matches(['\r', '\n']));
    let mut budget = 128_u64 * 1024 * 1024;
    for path in snapshot.entries.keys() {
        let file = root.join(path);
        let Ok(meta) = file.symlink_metadata() else {
            continue;
        };
        if !meta.is_file() || meta.len() > budget {
            continue;
        }
        budget -= meta.len();
        let Ok(mut input) = std::fs::File::open(file) else {
            continue;
        };
        let mut hash = Sha256::new();
        if std::io::copy(&mut input, &mut hash).is_ok() {
            snapshot
                .fingerprints
                .insert(path.clone(), hash.finalize().into());
        }
    }
}

/// Capture the state of the project's working tree.
///
/// VYNX invokes only `git` with fixed arguments and without a shell.
/// `GIT_OPTIONAL_LOCKS=0` prevents the check from interfering with an agent
/// running alongside it.
pub fn snapshot(project: &Path) -> GitSnapshot {
    let mut snapshot = GitSnapshot::default();

    let status = Command::new("git")
        .arg("-C")
        .arg(project)
        .args(["status", "--porcelain=v1", "-z", "--untracked-files=all"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .output();

    match status {
        Ok(output) if output.status.success() => {
            snapshot.is_repo = true;
            snapshot.entries = parse_porcelain_z(&output.stdout);
            if !snapshot.entries.is_empty() {
                fingerprint_dirty(project, &mut snapshot);
            }
        }
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            snapshot.error = Some(
                stderr
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .unwrap_or("git status failed")
                    .to_string(),
            );
            return snapshot;
        }
        Err(err) => {
            snapshot.error = Some(format!("git unavailable: {err}"));
            return snapshot;
        }
    }

    // Branch: symbolic ref, or short commit hash when in detached HEAD.
    if let Ok(output) = Command::new("git")
        .arg("-C")
        .arg(project)
        .args(["symbolic-ref", "--short", "-q", "HEAD"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .output()
        && output.status.success()
    {
        let branch = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !branch.is_empty() {
            snapshot.branch = Some(branch);
        }
    }
    if snapshot.branch.is_none()
        && let Ok(output) = Command::new("git")
            .arg("-C")
            .arg(project)
            .args(["rev-parse", "--short", "HEAD"])
            .env("GIT_OPTIONAL_LOCKS", "0")
            .stdin(Stdio::null())
            .output()
        && output.status.success()
    {
        let hash = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !hash.is_empty() {
            snapshot.branch = Some(hash);
        }
    }

    snapshot
}

/// Parse `git status --porcelain=v1 -z` output.
///
/// Entries are NUL-separated. Renames and copies occupy two fields: the new
/// path followed by the original path. The status code is `XY` without spaces
/// (` M` → `M`, `??` → `??`, `R ` → `R`).
pub fn parse_porcelain_z(bytes: &[u8]) -> BTreeMap<String, String> {
    let mut entries = BTreeMap::new();
    let mut fields = bytes.split(|byte| *byte == 0);

    while let Some(field) = fields.next() {
        if field.len() < 4 {
            continue;
        }
        let x = field[0] as char;
        let y = field[1] as char;
        if field[2] != b' ' {
            continue;
        }
        let path = String::from_utf8_lossy(&field[3..]).into_owned();
        if matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C') {
            let _original_path = fields.next();
        }
        let mut code: String = [x, y].into_iter().filter(|ch| *ch != ' ').collect();
        if code.is_empty() {
            code.push('?');
        }
        entries.insert(path, code);
    }

    entries
}

/// Compare "before" and "after" snapshots and return files currently modified
/// in the working tree. Files that were already modified before the run are
/// marked `preexisting` — VYNX cannot know from `git status` alone whether the
/// agent touched them.
///
/// `None` means changes were not tracked (not a git repository or git unavailable).
pub fn changed_files(before: &GitSnapshot, after: &GitSnapshot) -> Option<Vec<FileChange>> {
    if !before.is_repo || !after.is_repo {
        return None;
    }
    let changes = after
        .entries
        .iter()
        .filter(|(path, status)| {
            before.entries.get(*path) != Some(*status)
                || before
                    .fingerprints
                    .get(*path)
                    .is_none_or(|old| after.fingerprints.get(*path) != Some(old))
        })
        .map(|(path, status)| FileChange {
            path: path.clone(),
            status: status.clone(),
            preexisting: before.entries.contains_key(path),
        })
        .collect();
    let mut changes: Vec<FileChange> = changes;
    for path in before.entries.keys() {
        if !after.entries.contains_key(path) {
            changes.push(FileChange {
                path: path.clone(),
                status: "clean-or-removed".into(),
                preexisting: true,
            });
        }
    }
    Some(changes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::process::Output;

    fn temp_project(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "vynx-git-test-{tag}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(dir: &Path, args: &[&str]) -> Output {
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap()
    }

    fn init_repo(dir: &Path) {
        assert!(git(dir, &["init", "-q"]).status.success());
        assert!(
            git(dir, &["config", "user.email", "test@example.com"])
                .status
                .success()
        );
        assert!(
            git(dir, &["config", "user.name", "VYNX Test"])
                .status
                .success()
        );
        assert!(
            git(dir, &["config", "core.autocrlf", "false"])
                .status
                .success()
        );
        fs::write(dir.join("a.txt"), "one\n").unwrap();
        fs::write(dir.join("b.txt"), "two\n").unwrap();
        assert!(git(dir, &["add", "."]).status.success());
        assert!(git(dir, &["commit", "-q", "-m", "init"]).status.success());
    }

    #[test]
    fn parses_modified_renamed_and_untracked() {
        let dir = temp_project("parse");
        init_repo(&dir);
        fs::write(dir.join("a.txt"), "one!\n").unwrap();
        assert!(git(&dir, &["mv", "b.txt", "c.txt"]).status.success());
        fs::write(dir.join("new file.txt"), "new\n").unwrap();
        assert!(git(&dir, &["add", "-N", "new file.txt"]).status.success());

        let snap = snapshot(&dir);
        assert!(snap.is_repo, "{:?}", snap.error);
        assert!(snap.branch.is_some());
        assert_eq!(snap.entries.get("a.txt").map(String::as_str), Some("M"));
        assert_eq!(snap.entries.get("c.txt").map(String::as_str), Some("R"));
        assert!(!snap.entries.contains_key("b.txt"));
        assert_eq!(
            snap.entries.get("new file.txt").map(String::as_str),
            Some("A")
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn changed_files_marks_preexisting_and_ignores_clean() {
        let dir = temp_project("changes");
        init_repo(&dir);

        fs::write(dir.join("a.txt"), "already dirty\n").unwrap();
        let before = snapshot(&dir);
        fs::write(dir.join("a.txt"), "dirty and edited by agent\n").unwrap();
        fs::write(dir.join("b.txt"), "changed by agent\n").unwrap();
        fs::write(dir.join("new.txt"), "new\n").unwrap();
        let after = snapshot(&dir);

        let changes = changed_files(&before, &after).unwrap();
        let by_path: BTreeMap<&str, &FileChange> =
            changes.iter().map(|c| (c.path.as_str(), c)).collect();
        assert_eq!(changes.len(), 3);
        assert!(
            by_path["a.txt"].preexisting,
            "file was already modified before the run"
        );
        assert!(!by_path["b.txt"].preexisting);
        assert_eq!(by_path["b.txt"].status, "M");
        assert!(!by_path["new.txt"].preexisting);
        assert_eq!(by_path["new.txt"].status, "??");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn non_repo_and_missing_dir_are_not_repos() {
        let dir = temp_project("norepo");
        let snap = snapshot(&dir);
        assert!(!snap.is_repo);
        assert!(snap.entries.is_empty());
        assert!(snap.error.is_some());

        let missing = dir.join("missing");
        let snap = snapshot(&missing);
        assert!(!snap.is_repo);

        let repo = snapshot(&dir);
        assert!(changed_files(&repo, &snap).is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn detached_head_has_branch_or_hash() {
        let dir = temp_project("detached");
        init_repo(&dir);
        let head = String::from_utf8_lossy(&git(&dir, &["rev-parse", "HEAD"]).stdout)
            .trim()
            .to_string();
        assert!(
            git(&dir, &["checkout", "-q", "--detach", &head])
                .status
                .success()
        );
        let snap = snapshot(&dir);
        assert!(snap.is_repo);
        let branch = snap.branch.expect("expected branch or commit hash");
        assert!(!branch.is_empty());
        assert_ne!(branch, "main");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn porcelain_parser_handles_spaces_and_renames() {
        let data = b" M file with spaces.txt\0R  new.txt\0old.txt\0?? dir/untracked.txt\0";
        let entries = parse_porcelain_z(data);
        assert_eq!(entries["file with spaces.txt"], "M");
        assert_eq!(entries["new.txt"], "R");
        assert!(!entries.contains_key("old.txt"));
        assert_eq!(entries["dir/untracked.txt"], "??");
    }
}
