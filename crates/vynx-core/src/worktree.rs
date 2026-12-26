//! Isolated git worktrees for parallel and `--isolated` runs.
//!
//! Each step gets its own working tree at
//! `$VYNX_HOME/worktrees/<run-id>/<step>` and a temporary branch
//! `vynx-<run-id>-<step>`. Step changes are committed to that branch, after
//! which the merge strategy (`auto` / `manual` / `none`) decides what to do
//! with them. VYNX never operates on a dirty project working tree: a clean git
//! repository with at least one commit is required before creating worktrees.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};

use crate::error::VynxError;
use crate::git::{self, GitSnapshot};
use crate::model::MergeStatus;
use crate::run::{FileChange, MergeReport};
use crate::store::{RunStore, state_home, validate_run_id};

/// Maximum size of a saved diff per step (in characters).
pub const MAX_DIFF_CHARS: usize = 32_768;

/// Root directory for all worktrees: `$VYNX_HOME/worktrees` or `~/.vynx/worktrees`.
pub fn worktrees_root() -> PathBuf {
    state_home().join("worktrees")
}

/// Safe name fragment for a step directory or branch.
pub fn safe_slug(text: &str) -> String {
    let slug: String = text
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '-'
            }
        })
        .take(32)
        .collect();
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "step".to_string()
    } else {
        trimmed.to_string()
    }
}

fn run_tail(run_id: &str) -> String {
    let alnum: String = run_id
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect();
    let chars: Vec<char> = alnum.chars().collect();
    chars[chars.len().saturating_sub(6)..].iter().collect()
}

/// Step directory name inside a run directory: `01-task-abc123`.
///
/// The tail of `run_id` is appended so the worktree basename is unique across
/// runs: git derives its admin directory `.git/worktrees/<basename>` from the
/// folder name, and duplicate basenames across live worktrees cause collisions
/// (on Windows, removing one such worktree breaks the admin metadata of others).
pub fn step_dir_name(run_id: &str, step_index: usize, role: &str) -> String {
    let tail = run_tail(run_id);
    if tail.is_empty() {
        format!("{:02}-{}", step_index, safe_slug(role))
    } else {
        format!("{:02}-{}-{}", step_index, safe_slug(role), tail)
    }
}

/// Worktree path for a step inside the given root.
pub fn worktree_path_in(root: &Path, run_id: &str, step_index: usize, role: &str) -> PathBuf {
    root.join(run_id)
        .join(step_dir_name(run_id, step_index, role))
}

/// Worktree path for a step inside the default `$VYNX_HOME/worktrees`.
pub fn worktree_path(run_id: &str, step_index: usize, role: &str) -> PathBuf {
    worktree_path_in(&worktrees_root(), run_id, step_index, role)
}

/// Temporary branch name for a step: `vynx-<run-id>-<NN>-<slug>`.
pub fn worktree_branch(run_id: &str, step_index: usize, role: &str) -> String {
    format!("vynx-{run_id}-{:02}-{}", step_index, safe_slug(role))
}

/// Reconstruct branch name from a step directory name (for orphaned worktrees
/// without a history record).
fn branch_from_dir_name(run_id: &str, dir_name: &str) -> String {
    let tail = run_tail(run_id);
    let step_part = if tail.is_empty() {
        dir_name.to_string()
    } else {
        dir_name
            .strip_suffix(&format!("-{tail}"))
            .unwrap_or(dir_name)
            .to_string()
    };
    format!("vynx-{run_id}-{step_part}")
}

/// Format a path consistently for git on all platforms using forward slashes.
/// On Windows, `git worktree add` with backslashes creates a worktree that
/// `git worktree prune` later treats as stale and wipes admin directories for
/// all worktrees in the repo.
fn git_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.into_owned()
    }
}

fn git_cmd(cwd: &Path, args: &[&str]) -> std::io::Result<Output> {
    Command::new("git")
        .arg("-C")
        .arg(git_path(&strip_verbatim_prefix(cwd)))
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .output()
}

fn git_cmd_no_optional_locks(cwd: &Path, args: &[&str]) -> std::io::Result<Output> {
    Command::new("git")
        .arg("-C")
        .arg(git_path(&strip_verbatim_prefix(cwd)))
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_MERGE_AUTOEDIT", "no")
        .stdin(Stdio::null())
        .output()
}

fn first_stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("git command failed")
        .to_string()
}

/// Paths from `git status` that VYNX owns and ignores when checking for a dirty
/// working tree (`.vynx/config.json` and other files under `.vynx/`).
fn is_vynx_metadata(path: &str) -> bool {
    path == ".vynx" || path.starts_with(".vynx/") || path.starts_with(".vynx\\")
}

/// Verify that the project is a git repository with a commit and a clean
/// working tree (excluding `.vynx/`), and return the base commit `HEAD`.
pub fn ensure_clean_for_worktree(project: &Path) -> Result<String, VynxError> {
    let snapshot = git::snapshot(project);
    if !snapshot.is_repo {
        let reason = snapshot
            .error
            .unwrap_or_else(|| "directory is not a git repository".into());
        return Err(VynxError::message(format!(
            "isolated run requires a git repository with at least one commit: {reason}"
        )));
    }
    let dirty: Vec<&str> = snapshot
        .entries
        .keys()
        .filter(|path| !is_vynx_metadata(path))
        .map(String::as_str)
        .collect();
    if !dirty.is_empty() {
        let shown: Vec<&str> = dirty.iter().take(5).copied().collect();
        let suffix = if dirty.len() > shown.len() {
            format!(" and {} more", dirty.len() - shown.len())
        } else {
            String::new()
        };
        return Err(VynxError::message(format!(
            "git working tree has uncommitted changes: {}{suffix}. \
             Commit or stash them (`git stash`), then retry the worktree run.",
            shown.join(", ")
        )));
    }
    let output = git_cmd(project, &["rev-parse", "--verify", "HEAD"]).map_err(|err| {
        VynxError::message(format!("failed to run git to resolve base commit: {err}"))
    })?;
    if !output.status.success() {
        return Err(VynxError::message(format!(
            "git repository has no commits (HEAD not found): {}",
            first_stderr(&output)
        )));
    }
    let head = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if head.is_empty() {
        return Err(VynxError::message(
            "failed to determine base commit HEAD in git repository",
        ));
    }
    Ok(head)
}

fn validate_base_commit(base_commit: &str) -> Result<(), VynxError> {
    if base_commit.is_empty()
        || base_commit.len() > 80
        || !base_commit.chars().all(|ch| ch.is_ascii_hexdigit())
    {
        return Err(VynxError::message(format!(
            "invalid worktree base commit: {base_commit:?}"
        )));
    }
    Ok(())
}

fn validate_contained_path(root: &Path, path: &Path) -> Result<(), VynxError> {
    let safe = path.starts_with(root)
        && path != root
        && !path
            .components()
            .any(|component| matches!(component, Component::ParentDir));
    if !safe {
        return Err(VynxError::message(format!(
            "unsafe worktree path outside {}: {}",
            root.display(),
            path.display()
        )));
    }
    Ok(())
}

/// Created worktree for a step.
#[derive(Debug, Clone)]
pub struct CreatedWorktree {
    pub path: PathBuf,
    pub branch: String,
    pub base_commit: String,
}

/// Create a worktree and branch for a step from the base commit.
pub fn create_worktree(
    project: &Path,
    root: &Path,
    run_id: &str,
    step_index: usize,
    role: &str,
    base_commit: &str,
) -> Result<CreatedWorktree, VynxError> {
    validate_run_id(run_id)?;
    validate_base_commit(base_commit)?;
    let path = worktree_path_in(root, run_id, step_index, role);
    validate_contained_path(root, &path)?;
    if path.exists() {
        return Err(VynxError::message(format!(
            "worktree already exists: {}",
            path.display()
        )));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let branch = worktree_branch(run_id, step_index, role);
    let path_arg = git_path(&path);
    let output = git_cmd_no_optional_locks(
        project,
        &["worktree", "add", "-b", &branch, &path_arg, base_commit],
    )
    .map_err(|err| VynxError::message(format!("failed to run git worktree add: {err}")))?;
    if !output.status.success() {
        let _ = fs::remove_dir_all(&path);
        return Err(VynxError::message(format!(
            "failed to create worktree {path_arg}: {}",
            first_stderr(&output)
        )));
    }
    Ok(CreatedWorktree {
        path,
        branch,
        base_commit: base_commit.to_string(),
    })
}

/// Locate the worktree admin directory in `.git/worktrees/<id>` from the
/// `.git` file inside the working tree.
fn admin_dir_from_worktree(worktree: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(worktree.join(".git")).ok()?;
    let gitdir = text.trim().strip_prefix("gitdir:")?.trim();
    let gitdir = PathBuf::from(gitdir);
    let gitdir = if gitdir.is_absolute() {
        gitdir
    } else {
        worktree.join(gitdir)
    };
    let admin = strip_verbatim_prefix(&gitdir);
    is_worktree_admin_dir(&admin).then_some(admin)
}

/// Check that a path looks like a worktree admin directory:
/// `<repo>/.git/worktrees/<id>` containing a `gitdir` or `commondir` file.
fn is_worktree_admin_dir(admin: &Path) -> bool {
    if !admin.is_dir() {
        return false;
    }
    let name = admin
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    if name.is_empty() || name == "." || name == ".." {
        return false;
    }
    let parent_ok = admin
        .parent()
        .and_then(|p| p.file_name())
        .map(|n| n == "worktrees")
        .unwrap_or(false);
    if !parent_ok {
        return false;
    }
    admin.join("gitdir").is_file() || admin.join("commondir").is_file()
}

/// Locate the worktree admin directory from the common git dir and worktree folder name.
fn admin_dir_for(project: &Path, path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?;
    let output = git_cmd(
        project,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .ok()
    .filter(|out| out.status.success())?;
    let common = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if common.is_empty() {
        return None;
    }
    let admin = PathBuf::from(common).join("worktrees").join(name);
    is_worktree_admin_dir(&admin).then_some(admin)
}

/// Remove a worktree (and optionally its temporary branch).
///
/// The worktree path must always reside under `root` to prevent deleting
/// arbitrary paths if history is corrupted. The admin directory
/// `.git/worktrees/<id>` is removed directly because some Windows git builds
/// mistakenly prune valid worktrees during `git worktree prune`.
pub fn remove_worktree(
    project: &Path,
    root: &Path,
    path: &Path,
    branch: &str,
    delete_branch: bool,
) -> Result<(), VynxError> {
    validate_contained_path(root, path)?;
    let admin = admin_dir_from_worktree(path).or_else(|| admin_dir_for(project, path));
    if path.exists()
        && let Err(err) = fs::remove_dir_all(path)
    {
        return Err(VynxError::message(format!(
            "failed to remove worktree {}: {err}",
            path.display()
        )));
    }
    if let Some(admin) = admin
        && admin.is_dir()
    {
        let _ = fs::remove_dir_all(&admin);
    }
    if delete_branch && !branch.is_empty() {
        let _ = git_cmd_no_optional_locks(project, &["branch", "-D", branch]);
    }
    if let Some(parent) = path.parent() {
        remove_dir_if_empty(parent);
    }
    Ok(())
}

/// Remove a directory only if it is empty (some external deletion handlers on
/// Windows may recursively delete non-empty directories).
fn remove_dir_if_empty(dir: &Path) {
    let empty = fs::read_dir(dir)
        .map(|mut entries| entries.next().is_none())
        .unwrap_or(false);
    if empty {
        let _ = fs::remove_dir(dir);
    }
}

/// Commit step changes on its branch and return the commit hash, file list, and diff.
#[derive(Debug, Clone)]
pub struct WorktreeCommit {
    pub commit: Option<String>,
    pub changes: Option<Vec<FileChange>>,
    pub diff: Option<String>,
}

/// Commit all changes in a worktree (if any).
pub fn commit_worktree_changes(
    worktree: &Path,
    base_commit: &str,
    message: &str,
) -> Result<WorktreeCommit, VynxError> {
    let after = git::snapshot(worktree);
    if !after.is_repo {
        return Err(VynxError::message(format!(
            "worktree is not a git repository: {}",
            after.error.unwrap_or_default()
        )));
    }
    let clean_before = GitSnapshot {
        is_repo: true,
        ..Default::default()
    };
    let changes = git::changed_files(&clean_before, &after).unwrap_or_default();
    if changes.is_empty() {
        return Ok(WorktreeCommit {
            commit: None,
            changes: Some(changes),
            diff: None,
        });
    }

    let add = git_cmd_no_optional_locks(worktree, &["add", "-A"])
        .map_err(|err| VynxError::message(format!("failed to run git add in worktree: {err}")))?;
    if !add.status.success() {
        return Err(VynxError::message(format!(
            "failed to stage worktree changes: {}",
            first_stderr(&add)
        )));
    }
    let commit = git_cmd_no_optional_locks(
        worktree,
        &[
            "-c",
            "user.name=VYNX",
            "-c",
            "user.email=vynx@localhost",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--no-verify",
            "-m",
            message,
        ],
    )
    .map_err(|err| VynxError::message(format!("failed to run git commit in worktree: {err}")))?;
    if !commit.status.success() {
        return Err(VynxError::message(format!(
            "failed to commit worktree changes: {}",
            first_stderr(&commit)
        )));
    }
    let head = git_cmd_no_optional_locks(worktree, &["rev-parse", "HEAD"])
        .map_err(|err| VynxError::message(format!("failed to run git rev-parse: {err}")))?;
    if !head.status.success() {
        return Err(VynxError::message(format!(
            "failed to get worktree commit: {}",
            first_stderr(&head)
        )));
    }
    let commit_hash = String::from_utf8_lossy(&head.stdout).trim().to_string();

    let diff = git_cmd_no_optional_locks(
        worktree,
        &[
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--find-renames",
            &format!("{base_commit}..HEAD"),
        ],
    )
    .ok()
    .and_then(|output| {
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        truncate_diff(&text)
    });

    Ok(WorktreeCommit {
        commit: Some(commit_hash),
        changes: Some(changes),
        diff,
    })
}

fn truncate_diff(text: &str) -> Option<String> {
    if text.trim().is_empty() {
        return None;
    }
    if text.chars().count() <= MAX_DIFF_CHARS {
        return Some(text.to_string());
    }
    let head: String = text.chars().take(MAX_DIFF_CHARS).collect();
    Some(format!(
        "{head}\n…[diff truncated: showing {MAX_DIFF_CHARS} chars]"
    ))
}

/// Outcome of merging a step branch into the main project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeBranchOutcome {
    Merged { commit: String },
    Conflict { files: Vec<String> },
    Failed { message: String },
}

fn dirty_project_paths(project: &Path) -> Option<Vec<String>> {
    let snapshot = git::snapshot(project);
    if !snapshot.is_repo {
        return None;
    }
    Some(
        snapshot
            .entries
            .keys()
            .filter(|path| !is_vynx_metadata(path))
            .cloned()
            .collect(),
    )
}

/// Merge a step branch into the project's current branch via `git merge --no-ff`.
///
/// `expected_head` is the commit that must currently be the project's `HEAD`:
/// typically the run's base commit, or the previous merge commit for sequential
/// merges. If `HEAD` changed externally (e.g. the user made a commit while
/// agents were running), the merge is aborted to avoid overwriting their work.
///
/// On conflict, the merge is aborted (`git merge --abort`), conflicting files
/// are returned to the caller, and the step branch is preserved.
pub fn merge_branch(project: &Path, branch: &str, expected_head: &str) -> MergeBranchOutcome {
    let Some(dirty) = dirty_project_paths(project) else {
        return MergeBranchOutcome::Failed {
            message: "project is not a git repository".into(),
        };
    };
    if !dirty.is_empty() {
        return MergeBranchOutcome::Failed {
            message: format!(
                "project working tree has uncommitted changes: {}",
                dirty.iter().take(5).cloned().collect::<Vec<_>>().join(", ")
            ),
        };
    }
    let head = match git_cmd(project, &["rev-parse", "--verify", "HEAD"]) {
        Ok(output) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        }
        Ok(output) => {
            return MergeBranchOutcome::Failed {
                message: format!(
                    "failed to determine project HEAD: {}",
                    first_stderr(&output)
                ),
            };
        }
        Err(err) => {
            return MergeBranchOutcome::Failed {
                message: format!("git unavailable: {err}"),
            };
        }
    };
    if head != expected_head {
        return MergeBranchOutcome::Failed {
            message: format!(
                "project branch changed during the run (HEAD {}, expected {}); merge deferred",
                short_commit(&head),
                short_commit(expected_head)
            ),
        };
    }

    let merge = git_cmd_no_optional_locks(
        project,
        &[
            "-c",
            "user.name=VYNX",
            "-c",
            "user.email=vynx@localhost",
            "-c",
            "commit.gpgsign=false",
            "merge",
            "--no-edit",
            "--no-ff",
            branch,
        ],
    );
    let merge = match merge {
        Ok(output) => output,
        Err(err) => {
            return MergeBranchOutcome::Failed {
                message: format!("failed to run git merge: {err}"),
            };
        }
    };
    if merge.status.success() {
        let commit = git_cmd(project, &["rev-parse", "HEAD"])
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
            .filter(|hash| !hash.is_empty());
        return match commit {
            Some(commit) => MergeBranchOutcome::Merged { commit },
            None => MergeBranchOutcome::Failed {
                message: "git merge succeeded, but failed to determine the new project HEAD".into(),
            },
        };
    }

    let conflicts = git_cmd(project, &["diff", "--name-only", "--diff-filter=U", "-z"])
        .ok()
        .filter(|output| output.status.success())
        .map(|output| {
            output
                .stdout
                .split(|byte| *byte == 0)
                .filter(|field| !field.is_empty())
                .map(|field| String::from_utf8_lossy(field).into_owned())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let _ = git_cmd_no_optional_locks(project, &["merge", "--abort"]);
    if conflicts.is_empty() {
        MergeBranchOutcome::Failed {
            message: format!("git merge failed: {}", first_stderr(&merge)),
        }
    } else {
        MergeBranchOutcome::Conflict { files: conflicts }
    }
}

/// Short commit hash for display.
pub fn short_commit(commit: &str) -> String {
    commit.chars().take(12).collect()
}

/// Summary of pruning orphaned worktrees.
#[derive(Debug, Clone, Default)]
pub struct PruneReport {
    pub removed: Vec<PathBuf>,
    pub removed_branches: Vec<String>,
    pub pruned_repos: Vec<PathBuf>,
    pub errors: Vec<String>,
}

/// Strip the Windows `\\?\` verbatim prefix returned by `canonicalize`, which
/// not all git versions accept in `-C`.
pub fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

/// Try to locate the main repository from the `.git` file inside a worktree.
fn repo_root_from_worktree(worktree: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(worktree.join(".git")).ok()?;
    let gitdir = text.trim().strip_prefix("gitdir:")?.trim();
    let gitdir = PathBuf::from(gitdir);
    let gitdir = if gitdir.is_absolute() {
        gitdir
    } else {
        worktree.join(gitdir)
    };
    let gitdir = strip_verbatim_prefix(&gitdir.canonicalize().ok()?);
    let repo = gitdir.parent()?.parent()?.parent()?;
    if repo.is_dir() {
        Some(repo.to_path_buf())
    } else {
        None
    }
}

fn branch_is_preserved(record: &crate::run::RunRecord, step_index: usize) -> bool {
    record
        .merge
        .as_ref()
        .and_then(|report| {
            report
                .steps
                .iter()
                .find(|step| step.step_index == step_index)
        })
        .is_some_and(|step| !matches!(step.status, MergeStatus::Merged | MergeStatus::Skipped))
}

/// Remove worktrees left behind by finished or missing runs.
///
/// Active runs (record exists with a non-terminal status) are untouched;
/// `keep_run_id` additionally protects the current run. Branches intentionally
/// preserved by `manual` strategy or merge conflicts are not deleted.
pub fn prune_orphans(
    store: &RunStore,
    root: &Path,
    keep_run_id: Option<&str>,
) -> Result<PruneReport, VynxError> {
    let mut report = PruneReport::default();
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(report),
        Err(err) => return Err(err.into()),
    };
    // Collect entries first: on Windows, deleting directories during `read_dir`
    // iteration can terminate the traversal early.
    let run_dirs: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter(|entry| entry.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter_map(|entry| {
            let run_id = entry.file_name().to_str().map(str::to_string)?;
            if validate_run_id(&run_id).is_err() {
                return None;
            }
            Some((run_id, entry.path()))
        })
        .collect();
    for (run_id, run_dir) in run_dirs {
        if keep_run_id == Some(run_id.as_str()) {
            continue;
        }
        let record = match store.load(&run_id) {
            Ok(record) => {
                if !record.status.is_terminal() {
                    continue;
                }
                Some(record)
            }
            Err(VynxError::RunNotFound { .. }) => None,
            Err(_) => None,
        };
        let step_dirs: Vec<PathBuf> = fs::read_dir(&run_dir)
            .map(|items| {
                items
                    .flatten()
                    .filter(|item| item.file_type().map(|t| t.is_dir()).unwrap_or(false))
                    .map(|item| item.path())
                    .collect()
            })
            .unwrap_or_default();
        for path in step_dirs {
            let dir_name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_string();
            let record_step = record.as_ref().and_then(|rec| {
                rec.steps.iter().find(|step| {
                    step.worktree_path
                        .as_deref()
                        .map(|stored| Path::new(stored) == path.as_path())
                        .unwrap_or(false)
                        || step_dir_name(&run_id, step.index, &step.role) == dir_name
                })
            });
            let branch = record_step
                .and_then(|step| step.worktree_branch.clone())
                .unwrap_or_else(|| branch_from_dir_name(&run_id, &dir_name));
            let preserved = record_step
                .map(|step| branch_is_preserved(record.as_ref().unwrap(), step.index))
                .unwrap_or(false);
            let project = record
                .as_ref()
                .map(|rec| PathBuf::from(&rec.project.path))
                .or_else(|| repo_root_from_worktree(&path));
            if let Some(project) = project {
                match remove_worktree(&project, root, &path, &branch, !preserved) {
                    Ok(()) => {
                        report.removed.push(path.clone());
                        if !preserved {
                            report.removed_branches.push(branch);
                        }
                        if !report.pruned_repos.contains(&project) {
                            report.pruned_repos.push(project);
                        }
                    }
                    Err(err) => report.errors.push(err.to_string()),
                }
            } else if let Err(err) = fs::remove_dir_all(&path) {
                report.errors.push(format!(
                    "failed to remove orphaned worktree {}: {err}",
                    path.display()
                ));
            } else {
                report.removed.push(path.clone());
            }
        }
        remove_dir_if_empty(&run_dir);
    }
    Ok(report)
}

/// Human-readable merge report lines (for CLI and TUI).
pub fn merge_report_lines(report: &MergeReport) -> Vec<String> {
    let mut lines = vec![format!(
        "Merge results: {} (strategy {}) · base {}",
        report.status.label_ru(),
        report.strategy.as_str(),
        short_commit(&report.base_commit)
    )];
    for step in &report.steps {
        let mut line = format!(
            "  {} step {}. {} · {} · branch {}",
            step.status.label_ru(),
            step.step_index,
            step.role,
            step.branch,
            match &step.commit {
                Some(commit) => format!("commit {}", short_commit(commit)),
                None => "no changes".into(),
            }
        );
        if let Some(message) = &step.message {
            line.push_str(&format!(" · {message}"));
        }
        lines.push(line);
        for conflict in &step.conflicts {
            lines.push(format!("      conflict: {conflict}"));
        }
    }
    if let Some(message) = &report.message {
        lines.push(format!("  {message}"));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ProviderId, RunKind, RunStatus};
    use crate::run::{ProjectRef, StepRecord};
    use std::process::Output;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "vynx-worktree-test-{tag}-{}",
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
        init_repo_with(dir, &[]);
    }

    fn init_repo_with(dir: &Path, extra: &[&str]) {
        let mut args = vec!["init", "-q"];
        args.extend_from_slice(extra);
        let init = git(dir, &args);
        assert!(
            init.status.success(),
            "git init: {}",
            String::from_utf8_lossy(&init.stderr)
        );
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
        assert!(git(dir, &["add", "."]).status.success());
        assert!(git(dir, &["commit", "-q", "-m", "init"]).status.success());
    }

    #[test]
    fn create_commit_merge_and_cleanup_worktree() {
        let root = temp_dir("flow");
        let project = root.join("project");
        let worktrees = root.join("worktrees");
        fs::create_dir_all(&project).unwrap();
        init_repo(&project);
        let base = ensure_clean_for_worktree(&project).unwrap();

        let created = create_worktree(&project, &worktrees, "run-1", 1, "task", &base).unwrap();
        assert!(created.path.starts_with(&worktrees));
        assert!(
            created.path.ends_with("run-1/01-task-run1"),
            "{:?}",
            created.path
        );
        assert_eq!(created.branch, "vynx-run-1-01-task");
        fs::write(created.path.join("a.txt"), "two\n").unwrap();
        fs::write(created.path.join("new.txt"), "new\n").unwrap();

        let committed = commit_worktree_changes(&created.path, &base, "vynx: task").unwrap();
        assert!(committed.commit.is_some());
        let changes = committed.changes.unwrap();
        let paths: Vec<&str> = changes.iter().map(|c| c.path.as_str()).collect();
        assert!(paths.contains(&"a.txt"), "{paths:?}");
        assert!(paths.contains(&"new.txt"), "{paths:?}");
        let diff = committed.diff.unwrap();
        assert!(diff.contains("two"), "{diff}");

        let merged = merge_branch(&project, &created.branch, &base);
        assert!(
            matches!(merged, MergeBranchOutcome::Merged { .. }),
            "{merged:?}"
        );
        assert_eq!(fs::read_to_string(project.join("a.txt")).unwrap(), "two\n");
        assert_eq!(
            fs::read_to_string(project.join("new.txt")).unwrap(),
            "new\n"
        );

        remove_worktree(&project, &worktrees, &created.path, &created.branch, true).unwrap();
        assert!(!created.path.exists());
        let branches =
            String::from_utf8_lossy(&git(&project, &["branch", "--list"]).stdout).into_owned();
        assert!(!branches.contains("vynx-run-1-01-task"), "{branches}");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dirty_tree_and_non_git_are_refused() {
        let root = temp_dir("clean");
        let project = root.join("project");
        fs::create_dir_all(&project).unwrap();
        let err = ensure_clean_for_worktree(&project).unwrap_err().to_string();
        assert!(err.contains("git repository"), "{err}");

        init_repo(&project);
        // VYNX metadata files are not treated as user dirt.
        fs::create_dir_all(project.join(".vynx")).unwrap();
        fs::write(project.join(".vynx").join("config.json"), "{}\n").unwrap();
        assert!(ensure_clean_for_worktree(&project).is_ok());

        fs::write(project.join("a.txt"), "dirty\n").unwrap();
        let err = ensure_clean_for_worktree(&project).unwrap_err().to_string();
        assert!(err.contains("uncommitted"), "{err}");
        assert!(err.contains("a.txt"), "{err}");

        assert!(git(&project, &["checkout", "--", "a.txt"]).status.success());
        fs::write(project.join("untracked.txt"), "x\n").unwrap();
        let err = ensure_clean_for_worktree(&project).unwrap_err().to_string();
        assert!(err.contains("untracked.txt"), "{err}");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn conflicting_merge_aborts_and_reports_files() {
        let root = temp_dir("conflict");
        let project = root.join("project");
        let worktrees = root.join("worktrees");
        fs::create_dir_all(&project).unwrap();
        init_repo(&project);
        let base = ensure_clean_for_worktree(&project).unwrap();

        let first = create_worktree(&project, &worktrees, "run-c", 1, "one", &base).unwrap();
        let second = create_worktree(&project, &worktrees, "run-c", 2, "two", &base).unwrap();
        fs::write(first.path.join("a.txt"), "first\n").unwrap();
        fs::write(second.path.join("a.txt"), "second\n").unwrap();
        commit_worktree_changes(&first.path, &base, "one").unwrap();
        commit_worktree_changes(&second.path, &base, "two").unwrap();

        assert!(matches!(
            merge_branch(&project, &first.branch, &base),
            MergeBranchOutcome::Merged { .. }
        ));
        let head_after_first =
            String::from_utf8_lossy(&git(&project, &["rev-parse", "HEAD"]).stdout)
                .trim()
                .to_string();
        let outcome = merge_branch(&project, &second.branch, &head_after_first);
        match outcome {
            MergeBranchOutcome::Conflict { files } => {
                assert!(files.iter().any(|f| f == "a.txt"), "{files:?}");
            }
            other => panic!("expected conflict, got {other:?}"),
        }
        assert_eq!(
            fs::read_to_string(project.join("a.txt")).unwrap(),
            "first\n"
        );
        let status =
            String::from_utf8_lossy(&git(&project, &["status", "--porcelain"]).stdout).into_owned();
        assert!(
            status.trim().is_empty(),
            "working tree must be clean after abort: {status}"
        );

        remove_worktree(&project, &worktrees, &first.path, &first.branch, true).unwrap();
        remove_worktree(&project, &worktrees, &second.path, &second.branch, false).unwrap();
        let branches =
            String::from_utf8_lossy(&git(&project, &["branch", "--list"]).stdout).into_owned();
        assert!(branches.contains("vynx-run-c-02-two"), "{branches}");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn sha256_repo_with_crlf_and_spaces_in_paths() {
        let root = temp_dir("sha256 with spaces");
        let project = root.join("my project");
        let worktrees = root.join("vynx home").join("worktrees");
        fs::create_dir_all(&project).unwrap();
        init_repo_with(&project, &["--object-format=sha256"]);
        assert!(
            git(&project, &["config", "core.autocrlf", "true"])
                .status
                .success()
        );
        fs::write(project.join("crlf.txt"), "line1\r\nline2\r\n").unwrap();
        assert!(git(&project, &["add", "crlf.txt"]).status.success());
        assert!(
            git(&project, &["commit", "-q", "-m", "crlf"])
                .status
                .success()
        );

        let base = ensure_clean_for_worktree(&project).unwrap();
        assert_eq!(
            base.len(),
            64,
            "SHA-256 repository should produce a 64-character hash"
        );
        let created = create_worktree(&project, &worktrees, "run-sha", 1, "task", &base).unwrap();
        fs::write(created.path.join("crlf.txt"), "line1\r\nchanged\r\n").unwrap();
        let committed = commit_worktree_changes(&created.path, &base, "crlf change").unwrap();
        assert!(committed.commit.is_some());
        let outcome = merge_branch(&project, &created.branch, &base);
        assert!(
            matches!(outcome, MergeBranchOutcome::Merged { .. }),
            "{outcome:?}"
        );
        let merged = fs::read_to_string(project.join("crlf.txt")).unwrap();
        assert!(merged.contains("changed"), "{merged:?}");
        remove_worktree(&project, &worktrees, &created.path, &created.branch, true).unwrap();
        assert!(!created.path.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn prune_orphans_removes_terminal_and_missing_worktrees() {
        let root = temp_dir("prune");
        let project = root.join("project");
        let worktrees = root.join("worktrees");
        let store = RunStore::new(root.join("history"));
        fs::create_dir_all(&project).unwrap();
        init_repo(&project);
        let base = ensure_clean_for_worktree(&project).unwrap();

        // Finished run that still has a leftover worktree.
        let terminal = create_worktree(&project, &worktrees, "run-done", 1, "task", &base).unwrap();
        let mut record = crate::run::RunRecord::new_pending(
            "run-done".into(),
            RunKind::Single,
            "task".into(),
            ProjectRef {
                name: "project".into(),
                path: project.to_string_lossy().into_owned(),
            },
            None,
            vec![StepRecord::new_pending(
                1,
                "task",
                ProviderId::Codex,
                crate::model::AccessMode::WorkspaceWrite,
                None,
            )],
        );
        record.steps[0].worktree_path = Some(terminal.path.to_string_lossy().into_owned());
        record.steps[0].worktree_branch = Some(terminal.branch.clone());
        record.status = RunStatus::Succeeded;
        record.finished_at = Some(crate::run::now_rfc3339());
        store.create(&record).unwrap();

        // Missing run (no history record).
        let missing = create_worktree(&project, &worktrees, "run-gone", 1, "task", &base).unwrap();

        // Active run must not be touched.
        let active = create_worktree(&project, &worktrees, "run-live", 1, "task", &base).unwrap();
        let mut live_record = record.clone();
        live_record.id = "run-live".into();
        live_record.status = RunStatus::Running;
        live_record.finished_at = None;
        live_record.steps[0].worktree_path = Some(active.path.to_string_lossy().into_owned());
        live_record.steps[0].worktree_branch = Some(active.branch.clone());
        store.create(&live_record).unwrap();

        let report = prune_orphans(&store, &worktrees, None).unwrap();
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert!(!terminal.path.exists());
        assert!(!missing.path.exists());
        assert!(active.path.exists(), "active worktree must not be removed");
        let branches =
            String::from_utf8_lossy(&git(&project, &["branch", "--list"]).stdout).into_owned();
        assert!(!branches.contains("vynx-run-done-01-task"), "{branches}");
        assert!(!branches.contains("vynx-run-gone-01-task"), "{branches}");
        assert!(branches.contains("vynx-run-live-01-task"), "{branches}");

        remove_worktree(&project, &worktrees, &active.path, &active.branch, true).unwrap();
        fs::remove_dir_all(root).unwrap();
    }
}
