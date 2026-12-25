//! Изолированные git worktree для параллельных и `--isolated` запусков.
//!
//! Каждый шаг получает собственную рабочую копию в
//! `$VYNX_HOME/worktrees/<run-id>/<step>` и временную ветку
//! `vynx-<run-id>-<step>`. Изменения шага фиксируются коммитом в этой ветке,
//! после чего стратегия сведения (`auto` / `manual` / `none`) решает, что с
//! ними делать. VYNX никогда не работает с грязной рабочей копией проекта:
//! перед созданием worktree требуется чистый git-репозиторий с коммитом.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};

use crate::error::VynxError;
use crate::git::{self, GitSnapshot};
use crate::model::MergeStatus;
use crate::run::{FileChange, MergeReport};
use crate::store::{RunStore, state_home, validate_run_id};

/// Максимальный объём сохраняемого diff одного шага (в символах).
pub const MAX_DIFF_CHARS: usize = 32_768;

/// Корень всех worktree: `$VYNX_HOME/worktrees` или `~/.vynx/worktrees`.
pub fn worktrees_root() -> PathBuf {
    state_home().join("worktrees")
}

/// Безопасный фрагмент имени для папки/ветки шага.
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

/// Имя папки шага внутри каталога запуска: `01-task-abc123`.
///
/// Хвост из `run_id` добавляется, чтобы базовое имя каталога worktree было
/// уникальным между запусками: git выводит имя своего служебного каталога
/// `.git/worktrees/<basename>` из имени папки, и одинаковые basename у двух
/// живых worktree приводят к конфликту (на Windows git при удалении одного
/// такого worktree теряет служебные данные остальных).
pub fn step_dir_name(run_id: &str, step_index: usize, role: &str) -> String {
    let tail = run_tail(run_id);
    if tail.is_empty() {
        format!("{:02}-{}", step_index, safe_slug(role))
    } else {
        format!("{:02}-{}-{}", step_index, safe_slug(role), tail)
    }
}

/// Путь worktree шага внутри заданного корня.
pub fn worktree_path_in(root: &Path, run_id: &str, step_index: usize, role: &str) -> PathBuf {
    root.join(run_id)
        .join(step_dir_name(run_id, step_index, role))
}

/// Путь worktree шага в стандартном `$VYNX_HOME/worktrees`.
pub fn worktree_path(run_id: &str, step_index: usize, role: &str) -> PathBuf {
    worktree_path_in(&worktrees_root(), run_id, step_index, role)
}

/// Имя временной ветки шага: `vynx-<run-id>-<NN>-<slug>`.
pub fn worktree_branch(run_id: &str, step_index: usize, role: &str) -> String {
    format!("vynx-{run_id}-{:02}-{}", step_index, safe_slug(role))
}

/// Восстановить имя ветки по имени папки шага (для осиротевших worktree без
/// записи в истории).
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

/// Путь в виде, который git гарантированно понимает одинаково на всех
/// платформах: с прямыми слешами. На Windows `git worktree add` с обратными
/// слешами создаёт worktree, который потом `git worktree prune` считает
/// устаревшим и удаляет служебные каталоги всех worktree репозитория.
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
        .unwrap_or("git завершился с ошибкой")
        .to_string()
}

/// Пути из `git status`, которые VYNX считает «своими» и не принимает за
/// грязь пользователя (`.vynx/config.json` и остальные файлы `.vynx/`).
fn is_vynx_metadata(path: &str) -> bool {
    path == ".vynx" || path.starts_with(".vynx/") || path.starts_with(".vynx\\")
}

/// Проверить, что проект — git-репозиторий с коммитом и чистым рабочим
/// деревом (кроме `.vynx/`), и вернуть базовый коммит `HEAD`.
pub fn ensure_clean_for_worktree(project: &Path) -> Result<String, VynxError> {
    let snapshot = git::snapshot(project);
    if !snapshot.is_repo {
        let reason = snapshot
            .error
            .unwrap_or_else(|| "папка не является git-репозиторием".into());
        return Err(VynxError::message(format!(
            "изолированный запуск требует git-репозиторий с хотя бы одним коммитом: {reason}"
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
            format!(" и ещё {}", dirty.len() - shown.len())
        } else {
            String::new()
        };
        return Err(VynxError::message(format!(
            "рабочая копия git содержит незакоммиченные изменения: {}{suffix}. \
             Закоммитьте их или спрячьте (`git stash`), затем повторите запуск в worktree.",
            shown.join(", ")
        )));
    }
    let output = git_cmd(project, &["rev-parse", "--verify", "HEAD"]).map_err(|err| {
        VynxError::message(format!(
            "не удалось запустить git для проверки базового коммита: {err}"
        ))
    })?;
    if !output.status.success() {
        return Err(VynxError::message(format!(
            "в git-репозитории нет коммитов (HEAD не найден): {}",
            first_stderr(&output)
        )));
    }
    let head = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if head.is_empty() {
        return Err(VynxError::message(
            "не удалось определить базовый коммит HEAD в git-репозитории",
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
            "некорректный базовый коммит worktree: {base_commit:?}"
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
            "небезопасный путь worktree вне {}: {}",
            root.display(),
            path.display()
        )));
    }
    Ok(())
}

/// Созданный worktree шага.
#[derive(Debug, Clone)]
pub struct CreatedWorktree {
    pub path: PathBuf,
    pub branch: String,
    pub base_commit: String,
}

/// Создать worktree и ветку шага от базового коммита.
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
            "worktree уже существует: {}",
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
    .map_err(|err| VynxError::message(format!("не удалось запустить git worktree add: {err}")))?;
    if !output.status.success() {
        let _ = fs::remove_dir_all(&path);
        return Err(VynxError::message(format!(
            "не удалось создать worktree {path_arg}: {}",
            first_stderr(&output)
        )));
    }
    Ok(CreatedWorktree {
        path,
        branch,
        base_commit: base_commit.to_string(),
    })
}

/// Найти служебный каталог worktree в `.git/worktrees/<id>` по файлу `.git`
/// внутри самой рабочей копии.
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

/// Проверить, что путь похож на служебный каталог worktree:
/// `<что-то>/.git/worktrees/<id>` с файлом `gitdir` или `commondir`.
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

/// Служебный каталог worktree по общему каталогу git и имени папки worktree.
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

/// Удалить worktree (и при необходимости его временную ветку).
///
/// Папка worktree всегда должна находиться внутри `root` — это защищает от
/// удаления произвольных путей при повреждённой истории. Служебный каталог
/// `.git/worktrees/<id>` удаляется напрямую: `git worktree prune` на Windows
/// в некоторых сборках git ошибочно считает валидные worktree устаревшими и
/// удаляет их все.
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
            "не удалось удалить worktree {}: {err}",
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

/// Удалить каталог, только если он пуст (некоторые внешние обработчики
/// удаления на Windows могут рекурсивно снести непустой каталог).
fn remove_dir_if_empty(dir: &Path) {
    let empty = fs::read_dir(dir)
        .map(|mut entries| entries.next().is_none())
        .unwrap_or(false);
    if empty {
        let _ = fs::remove_dir(dir);
    }
}

/// Зафиксировать изменения шага в его ветке и вернуть коммит, список файлов и diff.
#[derive(Debug, Clone)]
pub struct WorktreeCommit {
    pub commit: Option<String>,
    pub changes: Option<Vec<FileChange>>,
    pub diff: Option<String>,
}

/// Закоммитить все изменения в worktree (если они есть).
pub fn commit_worktree_changes(
    worktree: &Path,
    base_commit: &str,
    message: &str,
) -> Result<WorktreeCommit, VynxError> {
    let after = git::snapshot(worktree);
    if !after.is_repo {
        return Err(VynxError::message(format!(
            "worktree не является git-репозиторием: {}",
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
        .map_err(|err| VynxError::message(format!("git add в worktree не запустился: {err}")))?;
    if !add.status.success() {
        return Err(VynxError::message(format!(
            "не удалось подготовить изменения worktree к коммиту: {}",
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
    .map_err(|err| VynxError::message(format!("git commit в worktree не запустился: {err}")))?;
    if !commit.status.success() {
        return Err(VynxError::message(format!(
            "не удалось закоммитить изменения worktree: {}",
            first_stderr(&commit)
        )));
    }
    let head = git_cmd_no_optional_locks(worktree, &["rev-parse", "HEAD"])
        .map_err(|err| VynxError::message(format!("git rev-parse не запустился: {err}")))?;
    if !head.status.success() {
        return Err(VynxError::message(format!(
            "не удалось получить коммит worktree: {}",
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
        "{head}\n…[diff сокращён: показано {MAX_DIFF_CHARS} символов]"
    ))
}

/// Результат слияния ветки шага в основной проект.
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

/// Влить ветку шага в текущую ветку проекта через `git merge --no-ff`.
///
/// `expected_head` — коммит, который сейчас должен быть `HEAD` проекта:
/// обычно базовый коммит запуска, а для нескольких последовательных слияний —
/// результат предыдущего слияния. Если `HEAD` изменился со стороны (например,
/// пользователь закоммитил что-то во время работы агентов), слияние не
/// выполняется, чтобы не затереть чужие изменения.
///
/// При конфликте слияние отменяется (`git merge --abort`), а список
/// конфликтных файлов возвращается вызывающему коду. Ветка шага не удаляется.
pub fn merge_branch(project: &Path, branch: &str, expected_head: &str) -> MergeBranchOutcome {
    let Some(dirty) = dirty_project_paths(project) else {
        return MergeBranchOutcome::Failed {
            message: "проект не является git-репозиторием".into(),
        };
    };
    if !dirty.is_empty() {
        return MergeBranchOutcome::Failed {
            message: format!(
                "рабочая копия проекта содержит незакоммиченные изменения: {}",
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
                    "не удалось определить HEAD проекта: {}",
                    first_stderr(&output)
                ),
            };
        }
        Err(err) => {
            return MergeBranchOutcome::Failed {
                message: format!("git недоступен: {err}"),
            };
        }
    };
    if head != expected_head {
        return MergeBranchOutcome::Failed {
            message: format!(
                "ветка проекта изменилась во время запуска (HEAD {}, ожидался {}); слияние отложено",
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
                message: format!("git merge не запустился: {err}"),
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
                message: "git merge выполнен, но не удалось определить новый HEAD проекта".into(),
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
            message: format!("git merge завершился с ошибкой: {}", first_stderr(&merge)),
        }
    } else {
        MergeBranchOutcome::Conflict { files: conflicts }
    }
}

/// Короткий хеш для вывода.
pub fn short_commit(commit: &str) -> String {
    commit.chars().take(12).collect()
}

/// Итог очистки осиротевших worktree.
#[derive(Debug, Clone, Default)]
pub struct PruneReport {
    pub removed: Vec<PathBuf>,
    pub removed_branches: Vec<String>,
    pub pruned_repos: Vec<PathBuf>,
    pub errors: Vec<String>,
}

/// Убрать Windows-префикс `\\?\`, который возвращает `canonicalize` и который
/// не все версии git понимают в `-C`.
pub fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

/// Попытаться определить основной репозиторий по файлу `.git` внутри worktree.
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

/// Удалить worktree, оставшиеся от завершённых или пропавших запусков.
///
/// Активные запуски (запись есть и статус не терминальный) не трогаются;
/// `keep_run_id` дополнительно защищает текущий запуск. Ветки, намеренно
/// сохранённые стратегией `manual` или из-за конфликта, не удаляются.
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
    // Сначала собираем список: на Windows удаление папок прямо во время
    // обхода `read_dir` может оборвать итерацию.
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
                    "не удалось удалить осиротевший worktree {}: {err}",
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

/// Человекочитаемые строки отчёта о сведении (для CLI и TUI).
pub fn merge_report_lines(report: &MergeReport) -> Vec<String> {
    let mut lines = vec![format!(
        "Сведение результатов: {} (стратегия {}) · база {}",
        report.status.label_ru(),
        report.strategy.as_str(),
        short_commit(&report.base_commit)
    )];
    for step in &report.steps {
        let mut line = format!(
            "  {} шаг {}. {} · {} · ветка {}",
            step.status.label_ru(),
            step.step_index,
            step.role,
            step.branch,
            match &step.commit {
                Some(commit) => format!("коммит {}", short_commit(commit)),
                None => "без изменений".into(),
            }
        );
        if let Some(message) = &step.message {
            line.push_str(&format!(" · {message}"));
        }
        lines.push(line);
        for conflict in &step.conflicts {
            lines.push(format!("      конфликт: {conflict}"));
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
        assert!(err.contains("git-репозиторий"), "{err}");

        init_repo(&project);
        // Файлы VYNX не считаются грязью пользователя.
        fs::create_dir_all(project.join(".vynx")).unwrap();
        fs::write(project.join(".vynx").join("config.json"), "{}\n").unwrap();
        assert!(ensure_clean_for_worktree(&project).is_ok());

        fs::write(project.join("a.txt"), "dirty\n").unwrap();
        let err = ensure_clean_for_worktree(&project).unwrap_err().to_string();
        assert!(err.contains("незакоммиченные"), "{err}");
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
            other => panic!("ожидался конфликт, получено {other:?}"),
        }
        assert_eq!(
            fs::read_to_string(project.join("a.txt")).unwrap(),
            "first\n"
        );
        let status =
            String::from_utf8_lossy(&git(&project, &["status", "--porcelain"]).stdout).into_owned();
        assert!(
            status.trim().is_empty(),
            "после abort рабочая копия должна быть чистой: {status}"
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
            "SHA-256 репозиторий должен дать 64-символьный хеш"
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

        // Завершённый запуск, у которого остался worktree.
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

        // Пропавший запуск (записи в истории нет).
        let missing = create_worktree(&project, &worktrees, "run-gone", 1, "task", &base).unwrap();

        // Активный запуск не должен трогаться.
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
        assert!(active.path.exists(), "активный worktree трогать нельзя");
        let branches =
            String::from_utf8_lossy(&git(&project, &["branch", "--list"]).stdout).into_owned();
        assert!(!branches.contains("vynx-run-done-01-task"), "{branches}");
        assert!(!branches.contains("vynx-run-gone-01-task"), "{branches}");
        assert!(branches.contains("vynx-run-live-01-task"), "{branches}");

        remove_worktree(&project, &worktrees, &active.path, &active.branch, true).unwrap();
        fs::remove_dir_all(root).unwrap();
    }
}
