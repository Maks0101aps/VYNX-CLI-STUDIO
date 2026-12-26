//! Интеграционные тесты CLI `vynx` с настоящим дочерним процессом.
//!
//! В качестве агентов используется `<корень воркспейса>/tests/fixtures/fake_agent.rs`, собранный
//! через `rustc` во временную папку. Каждый тест работает со своим
//! `VYNX_HOME` и своей папкой проекта, поэтому тесты не зависят от реальных
//! установленных CLI и не трогают настоящую историю пользователя.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use vynx_core::{AccessMode, ProviderId, RunKind, RunRecord, RunStatus};

// ---------------------------------------------------------------------------
// Сборка фейкового агента
// ---------------------------------------------------------------------------

fn fake_agent_bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("vynx-it-fake-agent-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(if cfg!(windows) {
            "fake_agent.exe"
        } else {
            "fake_agent"
        });
        let _ = fs::remove_file(&exe);
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tests")
            .join("fixtures")
            .join("fake_agent.rs");
        let output = Command::new("rustc")
            .args(["--edition", "2024", "-O", "-o"])
            .arg(&exe)
            .arg(&source)
            .output()
            .expect("не удалось запустить rustc для сборки fake_agent");
        assert!(
            output.status.success(),
            "rustc не собрал fake_agent:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        exe
    })
}

// ---------------------------------------------------------------------------
// Окружение теста
// ---------------------------------------------------------------------------

struct TestEnv {
    root: PathBuf,
    home: PathBuf,
    project: PathBuf,
    log: PathBuf,
}

impl TestEnv {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("vynx-it-{tag}-{}", vynx_core::new_run_id()));
        let home = root.join("home");
        let project = root.join("project");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&project).unwrap();
        let log = root.join("fake-log.jsonl");
        TestEnv {
            root,
            home,
            project,
            log,
        }
    }

    fn project_arg(&self) -> String {
        self.project.to_string_lossy().into_owned()
    }

    fn base_command(&self, args: &[String]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_vynx"));
        cmd.args(args)
            .current_dir(&self.root)
            .env("VYNX_HOME", &self.home)
            .env("FAKE_LOG", &self.log)
            .env_remove("FAKE_MODE")
            .env_remove("FAKE_FAIL_PROVIDER")
            .env_remove("FAKE_FAIL_MODE")
            .env_remove("FAKE_WRITE_FILE")
            .env_remove("FAKE_WRITE_CONTENT")
            .env_remove("FAKE_WRITE_FILE_CODEX")
            .env_remove("FAKE_WRITE_CONTENT_CODEX")
            .env_remove("FAKE_WRITE_FILE_GEMINI")
            .env_remove("FAKE_WRITE_CONTENT_GEMINI")
            .env_remove("FAKE_WRITE_FILE_OPENCODE")
            .env_remove("FAKE_WRITE_CONTENT_OPENCODE")
            .env_remove("FAKE_SLEEP_MS")
            .env_remove("FAKE_SLEEP_CODEX_MS")
            .env_remove("FAKE_SLEEP_GEMINI_MS")
            .env_remove("FAKE_SLEEP_OPENCODE_MS")
            .env_remove("FAKE_VERSION")
            .stdin(Stdio::null());
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_full(args, &[], None)
    }

    fn run_with_env(&self, args: &[&str], envs: &[(&str, &str)]) -> Output {
        self.run_full(args, envs, None)
    }

    fn run_with_stdin(&self, args: &[&str], stdin: &str) -> Output {
        self.run_full(args, &[], Some(stdin))
    }

    fn run_full(&self, args: &[&str], envs: &[(&str, &str)], stdin: Option<&str>) -> Output {
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        let mut cmd = self.base_command(&args);
        for (key, value) in envs {
            cmd.env(key, value);
        }
        match stdin {
            Some(text) => {
                cmd.stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
                let mut child = cmd.spawn().expect("не удалось запустить vynx");
                child
                    .stdin
                    .take()
                    .unwrap()
                    .write_all(text.as_bytes())
                    .unwrap();
                child.wait_with_output().unwrap()
            }
            None => cmd
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .output()
                .unwrap(),
        }
    }

    fn calls(&self) -> Vec<Value> {
        match fs::read_to_string(&self.log) {
            Ok(text) => text
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| serde_json::from_str(line).expect("строка fake-log не JSON"))
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    fn clear_calls(&self) {
        let _ = fs::remove_file(&self.log);
    }

    fn history_dir(&self) -> PathBuf {
        self.home.join("history")
    }

    /// Подтвердить доверие проекту с его текущими разрешениями.
    fn trust_project(&self) {
        let out = self.run(&["trust", "--project", &self.project_arg(), "--grant"]);
        assert_eq!(
            out.status.code(),
            Some(0),
            "не удалось подтвердить доверие к проекту:\n{}",
            describe(&out)
        );
    }

    /// Записать конфиг проекта и подтвердить его разрешения.
    fn set_project_config(&self, config: &Value) {
        write_project_config(&self.project, config);
        self.trust_project();
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

// ---------------------------------------------------------------------------
// Помощники
// ---------------------------------------------------------------------------

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn stdout(out: &Output) -> String {
    text(&out.stdout)
}

fn stderr(out: &Output) -> String {
    text(&out.stderr)
}

fn describe(out: &Output) -> String {
    format!(
        "код: {:?}\n--- stdout ---\n{}\n--- stderr ---\n{}",
        out.status.code(),
        stdout(out),
        stderr(out)
    )
}

fn stdout_json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|err| panic!("stdout не является JSON ({err}):\n{}", describe(out)))
}

fn stdout_record(out: &Output) -> RunRecord {
    serde_json::from_value::<RunRecord>(stdout_json(out)).unwrap_or_else(|err| {
        panic!(
            "stdout не является записью RunRecord ({err}):\n{}",
            describe(out)
        )
    })
}

fn write_json(path: &Path, value: &Value) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, serde_json::to_string_pretty(value).unwrap()).unwrap();
}

fn fake_binary_json() -> Value {
    json!(fake_agent_bin().to_string_lossy())
}

fn fake_providers() -> Value {
    let fake = fake_binary_json();
    json!({
        "codex": { "binary": fake },
        "gemini": { "binary": fake },
        "opencode": { "binary": fake },
    })
}

/// Настройки проекта с фейковыми агентами и дополнительными полями.
fn fake_config(extra: Value) -> Value {
    let mut config = json!({
        "version": 1,
        "providers": fake_providers(),
    });
    if let (Some(base), Some(extra)) = (config.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            base.insert(key.clone(), value.clone());
        }
    }
    config
}

fn write_project_config(project: &Path, config: &Value) {
    write_json(&project.join(".vynx").join("config.json"), config);
}

fn missing_binary_config(root: &Path) -> Value {
    let missing = root
        .join("no-such-agent-binary")
        .to_string_lossy()
        .into_owned();
    json!({
        "version": 1,
        "providers": {
            "codex": { "binary": missing },
            "gemini": { "binary": missing },
            "opencode": { "binary": missing },
        },
    })
}

fn git(project: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(project)
        .args(args)
        .output()
        .expect("git недоступен");
    assert!(
        out.status.success(),
        "git {:?} завершился с ошибкой:\n{}",
        args,
        stderr(&out)
    );
}

/// Инициализировать git-репозиторий с одним коммитом и `.gitignore` для `.vynx/`.
fn init_git_repo(project: &Path) {
    git(project, &["init", "-q"]);
    git(project, &["config", "user.email", "test@example.com"]);
    git(project, &["config", "user.name", "VYNX Test"]);
    git(project, &["config", "core.autocrlf", "false"]);
    fs::write(project.join(".gitignore"), ".vynx/\n").unwrap();
    fs::write(project.join("main.txt"), "начальное содержимое\n").unwrap();
    git(project, &["add", "."]);
    git(project, &["commit", "-q", "-m", "init"]);
}

fn call_args(call: &Value) -> Vec<String> {
    call["args"]
        .as_array()
        .expect("в fake-log нет args")
        .iter()
        .map(|arg| arg.as_str().unwrap().to_string())
        .collect()
}

fn call_provider(call: &Value) -> String {
    call["provider"].as_str().unwrap().to_string()
}

fn call_stdin(call: &Value) -> String {
    call["stdin"].as_str().unwrap_or_default().to_string()
}

/// Текст задания, который реально получил фейковый агент.
fn call_prompt(call: &Value) -> String {
    let args = call_args(call);
    match call_provider(call).as_str() {
        "codex" => call_stdin(call),
        "gemini" => args
            .iter()
            .find_map(|arg| arg.strip_prefix("--prompt="))
            .expect("gemini должен получить --prompt=...")
            .to_string(),
        "opencode" => {
            let sep = args
                .iter()
                .position(|arg| arg == "--")
                .expect("opencode должен получить разделитель --");
            args[sep + 1..].join(" ")
        }
        other => panic!("неизвестный провайдер в fake-log: {other}"),
    }
}

fn call_cwd(call: &Value) -> PathBuf {
    PathBuf::from(call["cwd"].as_str().expect("в fake-log нет cwd"))
}

fn assert_same_dir(actual: &Path, expected: &Path) {
    let actual = fs::canonicalize(actual)
        .unwrap_or_else(|err| panic!("не удалось канонизировать {}: {err}", actual.display()));
    let expected = fs::canonicalize(expected).unwrap();
    assert_eq!(
        actual, expected,
        "рабочий каталог агента должен быть папкой проекта"
    );
}

fn arg_position(args: &[String], needle: &str) -> Option<usize> {
    args.iter().position(|arg| arg == needle)
}

fn count_run_dirs(env: &TestEnv) -> usize {
    match fs::read_dir(env.history_dir()) {
        Ok(entries) => entries
            .flatten()
            .filter(|entry| entry.path().join("run.json").exists())
            .count(),
        Err(_) => 0,
    }
}

// ---------------------------------------------------------------------------
// doctor / providers / init
// ---------------------------------------------------------------------------

#[test]
fn doctor_and_providers_report_available_agents() {
    let env = TestEnv::new("doctor");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    // --- doctor --json ---
    let out = env.run(&["doctor", "--project", &project, "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let statuses = stdout_json(&out);
    let list = statuses
        .as_array()
        .expect("doctor --json должен вернуть массив");
    assert_eq!(list.len(), 3);
    let providers: Vec<&str> = list
        .iter()
        .map(|s| s["provider"].as_str().unwrap())
        .collect();
    assert_eq!(providers, ["codex", "gemini", "opencode"]);
    for status in list {
        assert_eq!(status["available"], json!(true), "{status}");
        let version = status["version"].as_str().unwrap();
        assert!(version.contains("fake-agent 1.0.0"), "версия: {version}");
        let binary = status["binary"].as_str().unwrap();
        assert!(binary.ends_with("fake_agent.exe") || binary.ends_with("fake_agent"));
        let hint = status["login_hint"].as_str().unwrap();
        assert!(!hint.is_empty());
    }
    let hint_by_provider: Vec<(&str, &str)> = list
        .iter()
        .map(|s| {
            (
                s["provider"].as_str().unwrap(),
                s["login_hint"].as_str().unwrap(),
            )
        })
        .collect();
    assert!(hint_by_provider[0].1.contains("codex login"));
    assert!(hint_by_provider[1].1.contains("gemini"));
    assert!(hint_by_provider[2].1.contains("opencode auth login"));

    // --- doctor (текст) ---
    let out = env.run(&["doctor", "--project", &project]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let body = stdout(&out);
    assert!(body.contains("VYNX doctor"), "{body}");
    assert_eq!(body.matches("[ok]").count(), 3, "{body}");
    assert!(body.contains("Codex"), "{body}");
    assert!(body.contains("Можно работать"), "{body}");
    assert!(body.contains("codex login"), "{body}");

    // --- providers --json и текст ---
    let out = env.run(&["providers", "--project", &project, "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let statuses = stdout_json(&out);
    assert_eq!(statuses.as_array().unwrap().len(), 3);

    let out = env.run(&["providers", "--project", &project]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let body = stdout(&out);
    assert!(body.contains("[ok] codex"), "{body}");
    assert!(body.contains("[ok] gemini"), "{body}");
    assert!(body.contains("[ok] opencode"), "{body}");
    assert!(
        env.calls().is_empty(),
        "doctor/providers не должны запускать агентов"
    );
}

#[test]
fn doctor_without_available_agents_returns_one() {
    let env = TestEnv::new("doctor-missing");
    env.set_project_config(&missing_binary_config(&env.root));
    let project = env.project_arg();

    let out = env.run(&["doctor", "--project", &project, "--json"]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let statuses = stdout_json(&out);
    for status in statuses.as_array().unwrap() {
        assert_eq!(status["available"], json!(false));
        assert!(
            status["error"].as_str().unwrap().contains("не найдена"),
            "{status}"
        );
    }

    let out = env.run(&["doctor", "--project", &project]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let body = stdout(&out);
    assert!(body.contains("Ни один агент не готов"), "{body}");
    assert_eq!(body.matches("[--]").count(), 3, "{body}");

    let out = env.run(&["providers", "--project", &project]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(stdout(&out).contains("[--] codex"));
}

#[test]
fn init_creates_template_and_requires_force_to_overwrite() {
    let env = TestEnv::new("init");
    let project = env.project_arg();
    let config_path = env.project.join(".vynx").join("config.json");

    let out = env.run(&["init", "--project", &project]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(
        stdout(&out).contains("Созданы настройки проекта"),
        "{}",
        stdout(&out)
    );
    assert!(stdout(&out).contains("vynx doctor"), "{}", stdout(&out));
    assert!(stdout(&out).contains("vynx trust"), "{}", stdout(&out));
    assert!(stdout(&out).contains("--grant"), "{}", stdout(&out));

    let saved: Value = serde_json::from_str(&fs::read_to_string(&config_path).unwrap()).unwrap();
    assert_eq!(saved["version"], json!(1));
    assert_eq!(saved["default_access"], json!("read-only"));
    let team = saved["team"]
        .as_array()
        .expect("в шаблоне должна быть команда");
    assert_eq!(team.len(), 3);
    assert_eq!(team[0]["role"], json!("planner"));
    assert_eq!(team[0]["agent"], json!("gemini"));
    assert_eq!(team[0]["access"], json!("read-only"));
    assert_eq!(team[1]["role"], json!("builder"));
    assert_eq!(team[1]["agent"], json!("codex"));
    assert_eq!(team[1]["access"], json!("workspace-write"));
    assert_eq!(team[2]["role"], json!("reviewer"));
    assert_eq!(team[2]["agent"], json!("opencode"));
    assert_eq!(team[2]["access"], json!("read-only"));
    for provider in ["codex", "gemini", "opencode"] {
        assert!(
            saved["providers"].get(provider).is_some(),
            "нет providers.{provider}"
        );
    }

    // Пользователь что-то поправил — повторный init без --force не должен затирать.
    let mut edited = saved.clone();
    edited["name"] = json!("мой-проект");
    write_json(&config_path, &edited);

    let out = env.run(&["init", "--project", &project]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(stderr(&out).contains("уже существуют"), "{}", stderr(&out));
    let unchanged: Value =
        serde_json::from_str(&fs::read_to_string(&config_path).unwrap()).unwrap();
    assert_eq!(unchanged["name"], json!("мой-проект"));

    // С --force шаблон перезаписывается.
    let out = env.run(&["init", "--project", &project, "--force"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let reset: Value = serde_json::from_str(&fs::read_to_string(&config_path).unwrap()).unwrap();
    assert!(reset.get("name").is_none());

    // Несуществующая папка проекта.
    let missing = env.root.join("нет-такого-проекта");
    let out = env.run(&["init", "--project", &missing.to_string_lossy()]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(
        stderr(&out).contains("проект не найден"),
        "{}",
        stderr(&out)
    );
}

// ---------------------------------------------------------------------------
// run — один агент
// ---------------------------------------------------------------------------

#[test]
fn run_single_codex_read_only_then_workspace_write() {
    let env = TestEnv::new("run-single");
    init_git_repo(&env.project);
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    // --- read-only: ничего не меняет, пишет историю и логи ---
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "codex",
            "--project",
            &project,
            "исправь баг",
            "--json",
        ],
        &[("FAKE_WRITE_FILE", "new_file.txt")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);

    assert_eq!(record.kind, RunKind::Single);
    assert_eq!(record.status, RunStatus::Succeeded);
    assert_eq!(record.task, "исправь баг");
    assert_eq!(record.project.name, "project");
    assert_eq!(
        fs::canonicalize(&record.project.path).unwrap(),
        fs::canonicalize(&env.project).unwrap()
    );
    assert!(record.duration_ms.is_some());
    assert!(record.finished_at.is_some());
    assert!(record.error.is_none());
    assert_eq!(record.steps.len(), 1);
    let step = &record.steps[0];
    assert_eq!(step.index, 1);
    assert_eq!(step.role, "task");
    assert_eq!(step.agent, ProviderId::Codex);
    assert_eq!(step.access, AccessMode::ReadOnly);
    assert_eq!(step.status, RunStatus::Succeeded);
    assert_eq!(step.exit_code, Some(0));
    assert_eq!(step.model, None);
    assert_eq!(step.log_dir.as_deref(), Some("steps/01-task"));
    let response = step.final_response.as_deref().unwrap();
    assert!(response.contains("FAKE codex ответ"), "{response}");
    assert!(response.contains("исправь баг"), "{response}");
    let usage = step.usage.as_ref().unwrap();
    assert_eq!(usage.input_tokens, Some(100));
    assert_eq!(usage.output_tokens, Some(20));
    assert_eq!(usage.total_tokens, Some(120));
    assert_eq!(usage.cached_input_tokens, Some(10));
    assert_eq!(record.changes, Some(vec![]), "read-only не меняет файлы");
    assert!(!env.project.join("new_file.txt").exists());

    // История и логи.
    let run_dir = env.history_dir().join(&record.id);
    assert!(run_dir.join("run.json").exists());
    let saved: RunRecord =
        serde_json::from_str(&fs::read_to_string(run_dir.join("run.json")).unwrap()).unwrap();
    assert_eq!(saved.steps[0].final_response, step.final_response);
    let stdout_log =
        fs::read_to_string(run_dir.join("steps").join("01-task").join("stdout.log")).unwrap();
    assert!(
        stdout_log.contains("\"type\":\"item.completed\""),
        "{stdout_log}"
    );
    assert!(stdout_log.contains("FAKE codex ответ"), "{stdout_log}");
    let stderr_log =
        fs::read_to_string(run_dir.join("steps").join("01-task").join("stderr.log")).unwrap();
    assert!(
        stderr_log.contains("\"--sandbox\" \"read-only\""),
        "{stderr_log}"
    );

    // Аргументы и stdin, которые получил агент.
    let calls = env.calls();
    assert_eq!(calls.len(), 1);
    let call = &calls[0];
    assert_eq!(call_provider(call), "codex");
    assert_eq!(
        call_args(call),
        [
            "exec",
            "--json",
            "--skip-git-repo-check",
            "--sandbox",
            "read-only",
            "-"
        ]
    );
    assert_eq!(call_stdin(call), "исправь баг");
    assert_same_dir(&call_cwd(call), &env.project);

    // --- workspace-write + --model: агент меняет файл, изменения попадают в запись ---
    env.clear_calls();
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "codex",
            "--project",
            &project,
            "добавь файл",
            "--access",
            "workspace-write",
            "--model",
            "gpt-test",
            "--json",
        ],
        &[
            ("FAKE_WRITE_FILE", "new_file.txt"),
            ("FAKE_WRITE_CONTENT", "содержимое агента\n"),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record2 = stdout_record(&out);
    assert_eq!(record2.status, RunStatus::Succeeded);
    assert_eq!(record2.steps[0].access, AccessMode::WorkspaceWrite);
    assert_eq!(record2.steps[0].model.as_deref(), Some("gpt-test"));
    let changes = record2
        .changes
        .as_ref()
        .expect("в git-репозитории изменения должны отслеживаться");
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0].path, "new_file.txt");
    assert_eq!(changes[0].status, "??");
    assert!(!changes[0].preexisting);
    assert_eq!(
        fs::read_to_string(env.project.join("new_file.txt")).unwrap(),
        "содержимое агента\n"
    );

    let calls = env.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        call_args(&calls[0]),
        [
            "exec",
            "--json",
            "--skip-git-repo-check",
            "--sandbox",
            "workspace-write",
            "--model",
            "gpt-test",
            "-"
        ]
    );
    assert_eq!(call_stdin(&calls[0]), "добавь файл");

    // Без --json: итоговый ответ в stdout, сводка — в stderr.
    env.clear_calls();
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "третий запуск",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(
        stdout(&out).starts_with("FAKE codex ответ"),
        "{}",
        stdout(&out)
    );
    let progress = stderr(&out);
    assert!(progress.contains("Агент: Codex"), "{progress}");
    assert!(progress.contains("read-only"), "{progress}");
    assert!(progress.contains("Готово за"), "{progress}");
    assert!(progress.contains("[codex]"), "{progress}");
    assert!(progress.contains("Логи и запись запуска:"), "{progress}");
    // new_file.txt остался с прошлого запуска, но в этом запуске не менялся:
    // снимки SHA-256 «до» и «после» совпадают, поэтому изменений за этот запуск нет.
    assert!(
        progress.contains("Рабочая копия git: изменений после запуска нет."),
        "{progress}"
    );
    assert!(!progress.contains("?? new_file.txt"), "{progress}");

    // --quiet: без хода работы, только итог.
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "тихий запуск",
        "--quiet",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(
        stdout(&out).contains("FAKE codex ответ"),
        "{}",
        stdout(&out)
    );
    assert!(!stderr(&out).contains("[codex]"), "{}", stderr(&out));
    assert!(stderr(&out).contains("Готово"), "{}", stderr(&out));
}

#[test]
fn run_outside_git_repo_reports_untracked_changes() {
    let env = TestEnv::new("run-nogit");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "задача без git",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(
        stdout(&out).contains("FAKE codex ответ"),
        "{}",
        stdout(&out)
    );
    assert!(
        stderr(&out).contains("изменения не отслеживались"),
        "{}",
        stderr(&out)
    );

    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "задача без git",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert!(
        record.changes.is_none(),
        "вне git изменения не отслеживаются"
    );
}

#[test]
fn run_task_sources_stdin_task_file_and_validation() {
    let env = TestEnv::new("run-tasks");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    // Задача из stdin.
    let out = env.run_with_stdin(
        &["run", "--agent", "gemini", "--project", &project, "--json"],
        "  задача из stdin\n",
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.task, "задача из stdin");
    assert_eq!(record.steps[0].agent, ProviderId::Gemini);
    assert!(
        record.steps[0]
            .final_response
            .as_deref()
            .unwrap()
            .contains("задача из stdin")
    );
    let calls = env.calls();
    assert_eq!(calls.len(), 1);
    let prompt = call_prompt(&calls[0]);
    assert!(prompt.ends_with("задача из stdin"), "{prompt}");
    assert!(call_args(&calls[0]).contains(&"--approval-mode=plan".to_string()));
    assert!(call_args(&calls[0]).contains(&"--output-format=json".to_string()));

    // Задача из --task-file.
    env.clear_calls();
    let task_file = env.root.join("task file.txt");
    fs::write(&task_file, "задача из файла\nвторая строка\n").unwrap();
    let out = env.run(&[
        "run",
        "--agent",
        "opencode",
        "--project",
        &project,
        "--task-file",
        &task_file.to_string_lossy(),
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.task, "задача из файла\nвторая строка");
    let calls = env.calls();
    assert_eq!(calls.len(), 1);
    let args = call_args(&calls[0]);
    assert_eq!(
        args,
        [
            "run",
            "--format",
            "json",
            "--agent",
            "plan",
            "--",
            "задача из файла\nвторая строка"
        ]
    );
    let response = record.steps[0].final_response.as_deref().unwrap();
    assert!(response.contains("задача из файла"), "{response}");
    assert!(record.steps[0].usage.as_ref().unwrap().total_tokens == Some(40));

    // Задача из --prompt.
    env.clear_calls();
    let out = env.run(&[
        "run",
        "--agent",
        "gemini",
        "--project",
        &project,
        "--prompt",
        "задача из --prompt",
        "--quiet",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert_eq!(env.calls().len(), 1);
    assert!(call_prompt(&env.calls()[0]).ends_with("задача из --prompt"));

    // Нет задачи (stdin пуст): запись в истории не создаётся.
    env.clear_calls();
    let runs_before = count_run_dirs(&env);
    let out = env.run(&["run", "--agent", "codex", "--project", &project]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(
        stderr(&out).contains("текст задачи пуст"),
        "{}",
        stderr(&out)
    );
    assert!(env.calls().is_empty(), "без задачи агент не запускается");
    assert_eq!(
        count_run_dirs(&env),
        runs_before,
        "без задачи запись в истории не создаётся"
    );

    // Пустая задача пробелами.
    let out = env.run(&["run", "--agent", "codex", "--project", &project, "   "]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(
        stderr(&out).contains("текст задачи пуст"),
        "{}",
        stderr(&out)
    );

    // Пустой --model.
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "задача",
        "--model=",
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(
        stderr(&out).contains("--model не может быть пустым"),
        "{}",
        stderr(&out)
    );
    assert!(env.calls().is_empty());

    // Несуществующий проект.
    let missing = env.root.join("нет-проекта");
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &missing.to_string_lossy(),
        "задача",
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(
        stderr(&out).contains("проект не найден"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn run_unavailable_agent_fails_before_creating_history() {
    let env = TestEnv::new("run-missing");
    env.set_project_config(&missing_binary_config(&env.root));
    let project = env.project_arg();

    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "задача",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let message = stderr(&out);
    assert!(message.contains("сейчас недоступен"), "{message}");
    assert!(message.contains("не найдена"), "{message}");
    assert!(message.contains("vynx doctor"), "{message}");
    assert!(
        stdout(&out).is_empty(),
        "в JSON-режиме stdout не должен засоряться: {}",
        stdout(&out)
    );
    assert!(
        !env.history_dir().exists(),
        "недоступный агент не создаёт запись в истории"
    );
}

#[test]
fn run_failures_are_classified_and_saved() {
    // --- квота ---
    let env = TestEnv::new("run-quota");
    init_git_repo(&env.project);
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "gemini",
            "--project",
            &project,
            "задача с квотой",
            "--json",
        ],
        &[("FAKE_MODE", "quota")],
    );
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(
        stdout(&out).len() > 2,
        "в JSON-режиме запись всё равно печатается"
    );
    let record = stdout_record(&out);
    assert_eq!(record.status, RunStatus::Failed);
    let step = &record.steps[0];
    assert_eq!(step.status, RunStatus::Failed);
    assert_eq!(step.exit_code, Some(1));
    assert!(step.final_response.is_none());
    let error = step.error.as_deref().unwrap();
    assert!(error.contains("кодом 1"), "{error}");
    assert!(error.contains("Too Many Requests"), "{error}");
    let hint = step.hint.as_deref().unwrap();
    assert!(hint.contains("не обходит лимиты"), "{hint}");
    assert!(
        record
            .error
            .as_deref()
            .unwrap()
            .contains("Too Many Requests")
    );
    let run_dir = env.history_dir().join(&record.id);
    assert!(run_dir.join("run.json").exists());
    let stderr_log =
        fs::read_to_string(run_dir.join("steps").join("01-task").join("stderr.log")).unwrap();
    assert!(stderr_log.contains("429"), "{stderr_log}");

    // Текстовая сводка показывает причину и подсказку.
    let out = env.run_with_env(
        &["run", "--agent", "gemini", "--project", &project, "ещё раз"],
        &[("FAKE_MODE", "quota")],
    );
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let summary = stderr(&out);
    assert!(summary.contains("Запуск завершился с ошибкой"), "{summary}");
    assert!(summary.contains("Причина:"), "{summary}");
    assert!(summary.contains("не обходит лимиты"), "{summary}");

    // --- авторизация ---
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "codex",
            "--project",
            &project,
            "задача без логина",
            "--json",
        ],
        &[("FAKE_MODE", "auth")],
    );
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let record = stdout_record(&out);
    let step = &record.steps[0];
    assert_eq!(step.failure_kind, Some(vynx_core::FailureKind::Auth));
    let hint = step.hint.as_deref().unwrap();
    assert!(hint.contains("не авторизован"), "{hint}");
    assert!(hint.contains("codex login"), "{hint}");

    // --- обычная ошибка без классификации ---
    env.clear_calls();
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "opencode",
            "--project",
            &project,
            "просто ошибка",
            "--json",
        ],
        &[("FAKE_MODE", "exit1")],
    );
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let record = stdout_record(&out);
    let step = &record.steps[0];
    assert_eq!(step.status, RunStatus::Failed);
    assert_eq!(step.failure_kind, None);
    assert_eq!(step.hint, None);
    assert!(
        step.error
            .as_deref()
            .unwrap()
            .contains("boom: fake failure")
    );
    assert!(
        serde_json::from_slice::<RunRecord>(&out.stdout).is_ok(),
        "в stdout должен быть только JSON-документ: {}",
        stdout(&out)
    );

    // --- пустой вывод при коде 0 ---
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "codex",
            "--project",
            &project,
            "пустой ответ",
            "--json",
        ],
        &[("FAKE_MODE", "empty")],
    );
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let record = stdout_record(&out);
    let step = &record.steps[0];
    assert_eq!(step.status, RunStatus::Failed);
    assert_eq!(step.exit_code, Some(0));
    assert_eq!(step.final_response, None);
    assert!(
        step.error.as_deref().unwrap().contains("без вывода"),
        "{:?}",
        step.error
    );
}

#[test]
fn prompt_text_cannot_inject_agent_flags() {
    let env = TestEnv::new("injection");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    // Gemini: промпт выглядит как флаги, но остаётся одним аргументом --prompt=...
    let evil = "--yolo --output-format=text";
    let out = env.run(&[
        "run",
        "--agent",
        "gemini",
        "--project",
        &project,
        "--json",
        "--",
        evil,
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let calls = env.calls();
    assert_eq!(calls.len(), 1);
    let args = call_args(&calls[0]);
    assert_eq!(
        args,
        vec![
            "--output-format=json".to_string(),
            "--approval-mode=plan".to_string(),
            format!("--prompt={evil}"),
        ]
    );
    assert!(
        !args
            .iter()
            .any(|arg| arg == "--yolo" || arg == "--output-format=text")
    );

    // Codex: промпт уходит в stdin, а не в аргументы.
    env.clear_calls();
    let evil = "--dangerously-bypass-approvals-and-sandbox";
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "--json",
        "--",
        evil,
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let calls = env.calls();
    assert_eq!(calls.len(), 1);
    let args = call_args(&calls[0]);
    assert!(!args.iter().any(|arg| arg == evil));
    assert_eq!(call_stdin(&calls[0]), evil);

    // OpenCode: промпт после `--`.
    env.clear_calls();
    let evil = "--auto --agent=build";
    let out = env.run(&[
        "run",
        "--agent",
        "opencode",
        "--project",
        &project,
        "--json",
        "--",
        evil,
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let calls = env.calls();
    let args = call_args(&calls[0]);
    assert_eq!(
        args,
        ["run", "--format", "json", "--agent", "plan", "--", evil]
    );
}

#[test]
fn project_default_access_and_global_config_merge() {
    let env = TestEnv::new("config-merge");
    init_git_repo(&env.project);
    let project = env.project_arg();

    // Глобальный конфиг: бинарники, модель и extra_args для Codex.
    write_json(
        &env.home.join("config.json"),
        &json!({
            "providers": {
                "codex": {
                    "binary": fake_binary_json(),
                    "model": "global-model",
                    "extra_args": ["--color", "never"]
                },
                "gemini": { "binary": fake_binary_json() },
                "opencode": { "binary": fake_binary_json() }
            }
        }),
    );
    // Проектный конфиг: своя модель и default_access.
    env.set_project_config(&json!({
        "version": 1,
        "name": "Демо",
        "default_access": "workspace-write",
        "providers": { "codex": { "model": "project-model" } }
    }));

    // Модель проекта важнее глобальной, extra_args наследуются, default_access применён.
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "codex",
            "--project",
            &project,
            "общая задача",
            "--json",
        ],
        &[
            ("FAKE_WRITE_FILE", "merged.txt"),
            ("FAKE_WRITE_CONTENT", "merged\n"),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.project.name, "Демо");
    assert_eq!(record.steps[0].access, AccessMode::WorkspaceWrite);
    assert_eq!(record.steps[0].model.as_deref(), Some("project-model"));
    let changes = record.changes.as_ref().unwrap();
    assert!(changes.iter().any(|c| c.path == "merged.txt"));
    let args = call_args(&env.calls()[0]);
    assert_eq!(
        args,
        [
            "exec",
            "--json",
            "--skip-git-repo-check",
            "--sandbox",
            "workspace-write",
            "--model",
            "project-model",
            "--color",
            "never",
            "-"
        ]
    );

    // --model перекрывает и проектную модель; --access перекрывает default_access.
    env.clear_calls();
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "задача",
        "--model",
        "cli-model",
        "--access",
        "read-only",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.steps[0].access, AccessMode::ReadOnly);
    assert_eq!(record.steps[0].model.as_deref(), Some("cli-model"));
    let args = call_args(&env.calls()[0]);
    let sandbox = arg_position(&args, "--sandbox").unwrap();
    assert_eq!(args[sandbox + 1], "read-only");
    let model = arg_position(&args, "--model").unwrap();
    assert_eq!(args[model + 1], "cli-model");
    assert_eq!(args.last().map(String::as_str), Some("-"));

    // Непустой extra_args проекта заменяет глобальный.
    env.clear_calls();
    env.set_project_config(&json!({
        "version": 1,
        "default_access": "read-only",
        "providers": { "codex": { "extra_args": ["--ephemeral"] } }
    }));
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "задача",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.steps[0].model.as_deref(), Some("global-model"));
    let args = call_args(&env.calls()[0]);
    assert!(args.contains(&"--ephemeral".to_string()), "{args:?}");
    assert!(!args.contains(&"--color".to_string()), "{args:?}");
    assert!(args.contains(&"--model".to_string()));
    // default_access проекта = read-only, хотя глобальных/проектных прав на запись нет.
    assert_eq!(record.steps[0].access, AccessMode::ReadOnly);

    // doctor учитывает глобальный конфиг (codex доступен через него).
    let out = env.run(&["doctor", "--project", &project, "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let statuses = stdout_json(&out);
    let codex = statuses
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["provider"] == json!("codex"))
        .unwrap();
    assert_eq!(codex["available"], json!(true));
}

#[test]
fn invalid_config_is_reported_with_path_and_reason() {
    let env = TestEnv::new("bad-config");
    let project = env.project_arg();

    let cases: Vec<(Value, &str)> = vec![
        (
            json!({ "version": 2 }),
            "неподдерживаемая версия конфигурации 2",
        ),
        (
            json!({ "version": 1, "unknown_field": true }),
            "unknown field",
        ),
        (json!({ "version": 1, "team": [] }), "команда `team` пуста"),
        (
            json!({
                "version": 1,
                "team": [{ "role": "custom", "agent": "gemini" }]
            }),
            "instructions",
        ),
        (
            json!({
                "version": 1,
                "team": [{ "role": "planner", "agent": "gemini", "access": "superuser" }]
            }),
            "unknown variant",
        ),
        (
            json!({
                "version": 1,
                "team": [{ "role": "planner", "agent": "gpt-5" }]
            }),
            "unknown variant",
        ),
        (
            json!({ "version": 1, "providers": { "codex": { "binary": "   " } } }),
            "binary не может быть пустым",
        ),
        (
            json!({ "version": 1, "providers": { "codex": { "timeout_secs": 0 } } }),
            "timeout_secs должен быть больше 0",
        ),
    ];

    for (config, expected) in cases {
        write_project_config(&env.project, &config);
        let out = env.run(&["team", "run", "--project", &project, "--plan"]);
        assert_eq!(
            out.status.code(),
            Some(1),
            "конфиг {config}:\n{}",
            describe(&out)
        );
        let message = stderr(&out);
        assert!(message.contains("ошибка в конфигурации"), "{message}");
        assert!(message.contains(".vynx"), "{message}");
        assert!(
            message.contains(expected),
            "ожидалось «{expected}» в:\n{message}"
        );
    }

    // Битый JSON.
    fs::write(env.project.join(".vynx").join("config.json"), "{ not json").unwrap();
    let out = env.run(&["run", "--agent", "codex", "--project", &project, "задача"]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(
        stderr(&out).contains("некорректный JSON"),
        "{}",
        stderr(&out)
    );

    // Битый глобальный конфиг тоже приводит к понятной ошибке.
    env.set_project_config(&fake_config(json!({})));
    write_json(&env.home.join("config.json"), &json!({ "bad": 1 }));
    let out = env.run(&["doctor", "--project", &project]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let message = stderr(&out);
    assert!(message.contains("config.json"), "{message}");
    assert!(message.contains("unknown field"), "{message}");
}

#[test]
fn untrusted_project_config_requires_explicit_grant() {
    let env = TestEnv::new("trust");
    init_git_repo(&env.project);
    let project = env.project_arg();
    write_project_config(&env.project, &fake_config(json!({})));

    // До подтверждения опасный конфиг проекта не используется.
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "задача",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let message = stderr(&out);
    assert!(message.contains("Проект не доверен"), "{message}");
    assert!(message.contains(".vynx"), "{message}");
    for provider in ["codex", "gemini", "opencode"] {
        assert!(
            message.contains(&format!("providers.{provider}.binary = ")),
            "{message}"
        );
    }
    assert!(message.contains("vynx trust"), "{message}");
    assert!(stdout(&out).is_empty(), "{}", stdout(&out));
    assert!(env.calls().is_empty(), "агент не должен запускаться");
    assert!(!env.history_dir().exists(), "история не должна создаваться");

    // Статус без --grant: доверия нет, показаны запрошенные разрешения.
    let out = env.run(&["trust", "--project", &project, "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let info = stdout_json(&out);
    assert_eq!(info["state"], json!("untrusted"));
    assert_eq!(info["trusted"], json!(false));
    assert_eq!(info["allowed"], json!(false));
    assert_eq!(info["requires_trust"], json!(true));
    let permissions = info["permissions"].as_array().unwrap();
    assert!(
        permissions.iter().any(|line| line
            .as_str()
            .unwrap()
            .starts_with("providers.codex.binary = ")),
        "{permissions:?}"
    );
    let canonical_project = info["project"].as_str().unwrap().to_string();

    let out = env.run(&["trust", "--project", &project]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let text = stdout(&out);
    assert!(text.contains("Статус доверия: не доверен"), "{text}");
    assert!(text.contains("--grant"), "{text}");

    // Явное подтверждение снимает блокировку.
    let out = env.run(&["trust", "--project", &project, "--grant", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let granted = stdout_json(&out);
    assert_eq!(granted["trusted"], json!(true));
    assert_eq!(granted["allowed"], json!(true));
    assert_eq!(granted["state"], json!("trusted"));

    let out = env.run(&["trust", "--list", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let list = stdout_json(&out);
    let entries = list.as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["path"], json!(canonical_project));

    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "задача",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.status, RunStatus::Succeeded);
    assert_eq!(env.calls().len(), 1);

    // Изменение опасного разрешения в конфиге делает доверие устаревшим.
    env.clear_calls();
    let mut changed = fake_config(json!({}));
    changed["providers"]["codex"]["extra_args"] = json!(["--color", "never"]);
    write_project_config(&env.project, &changed);
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "задача",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let message = stderr(&out);
    assert!(message.contains("устарело"), "{message}");
    assert!(
        message.contains("+ providers.codex.extra_args = [\"--color\" \"never\"]"),
        "{message}"
    );
    assert!(env.calls().is_empty(), "агент не должен запускаться");
    assert_eq!(count_run_dirs(&env), 1, "новая запись не создаётся");

    let out = env.run(&["trust", "--project", &project, "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let stale = stdout_json(&out);
    assert_eq!(stale["state"], json!("changed"));
    assert_eq!(stale["trusted"], json!(false));
    assert_eq!(stale["allowed"], json!(false));
    assert_eq!(
        stale["added"],
        json!(["providers.codex.extra_args = [\"--color\" \"never\"]"])
    );
    assert_eq!(stale["removed"], json!([]));

    // Повторное подтверждение и изменение только модели доверие не сбрасывает.
    let out = env.run(&["trust", "--project", &project, "--grant"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));

    let mut safe_edit = changed.clone();
    safe_edit["providers"]["codex"]["model"] = json!("gpt-test");
    safe_edit["name"] = json!("Новое имя");
    write_project_config(&env.project, &safe_edit);
    let out = env.run(&["trust", "--project", &project, "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let info = stdout_json(&out);
    assert_eq!(info["state"], json!("trusted"));
    assert_eq!(info["allowed"], json!(true));

    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "задача",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert_eq!(env.calls().len(), 1);

    // Отзыв доверия снова блокирует запуск.
    env.clear_calls();
    let out = env.run(&["trust", "--project", &project, "--revoke"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(stdout(&out).contains("отозвано"), "{}", stdout(&out));
    let out = env.run(&["run", "--agent", "codex", "--project", &project, "задача"]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(
        stderr(&out).contains("Проект не доверен"),
        "{}",
        stderr(&out)
    );
    assert!(env.calls().is_empty());
}

#[test]
fn safe_project_config_needs_no_trust_and_uses_global_binaries() {
    let env = TestEnv::new("trust-safe");
    init_git_repo(&env.project);
    write_json(
        &env.home.join("config.json"),
        &json!({ "providers": fake_providers() }),
    );
    // Опасных полей нет: binary берётся из глобального конфига, доступ read-only.
    write_project_config(
        &env.project,
        &json!({
            "version": 1,
            "name": "Безопасный",
            "default_access": "read-only",
            "providers": { "codex": { "model": "project-model" } }
        }),
    );
    let project = env.project_arg();

    let out = env.run(&["trust", "--project", &project, "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let info = stdout_json(&out);
    assert_eq!(info["state"], json!("not_required"));
    assert_eq!(info["allowed"], json!(true));
    assert_eq!(info["requires_trust"], json!(false));

    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "задача",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.status, RunStatus::Succeeded);
    assert_eq!(record.project.name, "Безопасный");
    assert_eq!(record.steps[0].model.as_deref(), Some("project-model"));
    assert_eq!(record.steps[0].access, AccessMode::ReadOnly);
    assert_eq!(env.calls().len(), 1);
    assert_same_dir(&call_cwd(&env.calls()[0]), &env.project);
}

#[test]
fn extra_args_cannot_escalate_access_mode() {
    let env = TestEnv::new("access-extra-args");
    init_git_repo(&env.project);
    let project = env.project_arg();
    let mut config = fake_config(json!({}));
    config["providers"]["codex"]["extra_args"] = json!(["--sandbox", "danger-full-access"]);
    env.set_project_config(&config);

    // read-only запуск не должен позволить extra_args сменить песочницу.
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "задача",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let message = stderr(&out);
    assert!(message.contains("меняет режим доступа"), "{message}");
    assert!(message.contains("extra_args"), "{message}");
    assert!(message.contains("--sandbox"), "{message}");
    assert!(stdout(&out).is_empty(), "{}", stdout(&out));
    assert!(env.calls().is_empty(), "агент не должен запускаться");
    assert!(!env.history_dir().exists());

    // doctor тоже показывает причину, а не «готов».
    let out = env.run(&["doctor", "--project", &project, "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let statuses = stdout_json(&out);
    let codex = statuses
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["provider"] == json!("codex"))
        .unwrap();
    assert_eq!(codex["available"], json!(false));
    assert!(
        codex["error"]
            .as_str()
            .unwrap()
            .contains("меняет режим доступа"),
        "{codex}"
    );

    // Команда, где builder использует Codex, тоже не стартует.
    config["providers"]["codex"]["extra_args"] =
        json!(["--dangerously-bypass-approvals-and-sandbox"]);
    env.set_project_config(&config);
    let out = env.run(&["team", "run", "--project", &project, "задача"]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let message = stderr(&out);
    assert!(message.contains("команда не запущена"), "{message}");
    assert!(message.contains("меняет режим доступа"), "{message}");
    assert!(env.calls().is_empty());
    assert!(!env.history_dir().exists());
}

#[test]
fn timeout_stops_agent_and_marks_step_timeout() {
    let env = TestEnv::new("timeout");
    init_git_repo(&env.project);
    let project = env.project_arg();
    let mut config = fake_config(json!({}));
    config["providers"]["codex"]["extra_args"] = json!(["--vynx-fake-sleep"]);
    config["providers"]["codex"]["timeout_secs"] = json!(1);
    config["providers"]["gemini"]["extra_args"] = json!(["--vynx-fake-sleep"]);
    config["providers"]["gemini"]["timeout_secs"] = json!(60);
    env.set_project_config(&config);

    // 1. Лимит из конфига провайдера (timeout_secs = 1).
    let started = Instant::now();
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "долгая задача",
        "--json",
    ]);
    let elapsed = started.elapsed();
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.status, RunStatus::Failed);
    let step = &record.steps[0];
    assert_eq!(step.status, RunStatus::Failed);
    assert_eq!(step.failure_kind, Some(vynx_core::FailureKind::Timeout));
    assert_eq!(step.final_response, None);
    let error = step.error.as_deref().unwrap();
    assert!(
        error.contains("таймаут") || error.contains("лимит времени"),
        "{error}"
    );
    assert!(error.contains("1 с"), "{error}");
    let hint = step.hint.as_deref().unwrap();
    assert!(hint.contains("--timeout"), "{hint}");
    assert!(hint.contains("providers.codex.timeout_secs"), "{hint}");
    assert!(
        elapsed >= Duration::from_millis(900),
        "таймаут сработал слишком рано: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(10),
        "таймаут сработал слишком поздно: {elapsed:?}"
    );
    let run_dir = env.history_dir().join(&record.id);
    assert!(
        run_dir
            .join("steps")
            .join("01-task")
            .join("stdout.log")
            .exists()
    );
    assert!(
        run_dir
            .join("steps")
            .join("01-task")
            .join("stderr.log")
            .exists()
    );

    // Текстовая сводка показывает причину и подсказку.
    let out = env.run(&["run", "--agent", "codex", "--project", &project, "ещё раз"]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let summary = stderr(&out);
    assert!(summary.contains("Запуск завершился с ошибкой"), "{summary}");
    assert!(summary.contains("Причина:"), "{summary}");
    assert!(
        summary.contains("таймаут") || summary.contains("лимит времени"),
        "{summary}"
    );
    assert!(summary.contains("--timeout"), "{summary}");

    // 2. --timeout перекрывает timeout_secs из конфига (60 с → 1 с).
    let started = Instant::now();
    let out = env.run(&[
        "run",
        "--agent",
        "gemini",
        "--project",
        &project,
        "долгая задача",
        "--timeout",
        "1",
        "--json",
    ]);
    let elapsed = started.elapsed();
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(
        record.steps[0].failure_kind,
        Some(vynx_core::FailureKind::Timeout)
    );
    assert!(
        record.steps[0].error.as_deref().unwrap().contains("1 с"),
        "{:?}",
        record.steps[0].error
    );
    assert!(elapsed < Duration::from_secs(10), "{elapsed:?}");

    // 3. В команде таймаут шага останавливает цепочку, остальные шаги остаются ожидающими.
    let mut config = fake_config(json!({}));
    config["providers"]["codex"]["timeout_secs"] = json!(1);
    env.set_project_config(&config);
    env.clear_calls();
    let started = Instant::now();
    let out = env.run_with_env(
        &[
            "team",
            "run",
            "--project",
            &project,
            "командная задача",
            "--json",
        ],
        &[("FAKE_FAIL_PROVIDER", "codex"), ("FAKE_FAIL_MODE", "sleep")],
    );
    let elapsed = started.elapsed();
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.status, RunStatus::Failed);
    assert_eq!(record.steps[0].status, RunStatus::Succeeded);
    assert_eq!(record.steps[1].status, RunStatus::Failed);
    assert_eq!(
        record.steps[1].failure_kind,
        Some(vynx_core::FailureKind::Timeout)
    );
    assert_eq!(record.steps[2].status, RunStatus::Pending);
    assert!(
        record.error.as_deref().unwrap().contains("builder"),
        "{:?}",
        record.error
    );
    let providers: Vec<String> = env.calls().iter().map(call_provider).collect();
    assert_eq!(providers, ["gemini", "codex"]);
    assert!(elapsed < Duration::from_secs(15), "{elapsed:?}");

    // 4. Некорректный --timeout отклоняется парсером аргументов.
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "задача",
        "--timeout",
        "0",
    ]);
    assert_eq!(out.status.code(), Some(2), "{}", describe(&out));
}

#[test]
fn strict_parsing_rejects_malformed_and_missing_answers() {
    let env = TestEnv::new("strict-parsing");
    init_git_repo(&env.project);
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let cases: &[(&str, &str, &str)] = &[
        ("codex", "malformed", "некорректная JSON-строка"),
        ("codex", "missing", "agent_message"),
        ("gemini", "malformed", "некорректный JSON"),
        ("gemini", "missing", "response"),
        ("opencode", "malformed", "некорректная JSON-строка"),
        ("opencode", "missing", "text"),
        ("gemini", "plain", "обычный текст"),
    ];
    for (agent, mode, needle) in cases {
        env.clear_calls();
        let out = env.run_with_env(
            &[
                "run",
                "--agent",
                agent,
                "--project",
                &project,
                "строгая проверка",
                "--json",
            ],
            &[("FAKE_MODE", mode)],
        );
        let context = format!("{agent}/{mode}");
        assert_eq!(out.status.code(), Some(1), "{context}: {}", describe(&out));
        let record = stdout_record(&out);
        assert_eq!(record.status, RunStatus::Failed, "{context}");
        let step = &record.steps[0];
        assert_eq!(step.status, RunStatus::Failed, "{context}");
        assert_eq!(step.exit_code, Some(0), "{context}");
        assert_eq!(
            step.failure_kind,
            Some(vynx_core::FailureKind::InvalidResponse),
            "{context}: {:?}",
            step.error
        );
        assert_eq!(step.final_response, None, "{context}");
        let error = step.error.as_deref().expect("должна быть причина");
        assert!(error.contains(needle), "{context}: {error}");
        let hint = step.hint.as_deref().expect("должна быть подсказка");
        assert!(hint.contains("--plain-text"), "{context}: {hint}");
        assert!(
            hint.contains(&format!("providers.{agent}.plain_text = true")),
            "{context}: {hint}"
        );
        assert!(hint.contains("vynx doctor"), "{context}: {hint}");
        assert_eq!(
            env.calls().len(),
            1,
            "{context}: агент запускается один раз"
        );

        let run_dir = env.history_dir().join(&record.id);
        assert!(
            run_dir
                .join("steps")
                .join("01-task")
                .join("stdout.log")
                .exists(),
            "{context}: логи шага должны сохраняться"
        );
    }
}

#[test]
fn plain_text_compatibility_mode_is_explicit() {
    let env = TestEnv::new("plain-text");
    init_git_repo(&env.project);
    let project = env.project_arg();

    // 1. Режим из конфига проекта (проект должен быть подтверждён).
    let mut config = fake_config(json!({}));
    config["providers"]["codex"]["plain_text"] = json!(true);
    env.set_project_config(&config);
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "codex",
            "--project",
            &project,
            "текст",
            "--json",
        ],
        &[("FAKE_MODE", "plain")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.status, RunStatus::Succeeded);
    assert_eq!(
        record.steps[0].final_response.as_deref(),
        Some("обычный текст от фейкового агента codex (не JSON)")
    );
    assert_eq!(record.steps[0].failure_kind, None);

    // 2. Конфиг Gemini тоже поддерживает режим совместимости.
    let mut config = fake_config(json!({}));
    config["providers"]["gemini"]["plain_text"] = json!(true);
    env.set_project_config(&config);
    env.clear_calls();
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "gemini",
            "--project",
            &project,
            "текст",
            "--json",
        ],
        &[("FAKE_MODE", "plain")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert!(
        record.steps[0]
            .final_response
            .as_deref()
            .unwrap()
            .contains("фейкового агента gemini")
    );

    // 3. Флаг --plain-text включает режим без правки конфига.
    env.set_project_config(&fake_config(json!({})));
    env.clear_calls();
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "opencode",
            "--project",
            &project,
            "текст",
            "--plain-text",
            "--json",
        ],
        &[("FAKE_MODE", "plain")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert!(
        record.steps[0]
            .final_response
            .as_deref()
            .unwrap()
            .contains("фейкового агента opencode")
    );

    // 4. В команде флаг применяется ко всем шагам.
    env.clear_calls();
    let out = env.run_with_env(
        &[
            "team",
            "run",
            "--project",
            &project,
            "общая задача",
            "--plain-text",
            "--json",
        ],
        &[("FAKE_MODE", "plain")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.status, RunStatus::Succeeded);
    assert_eq!(
        record
            .steps
            .iter()
            .map(|step| step.status)
            .collect::<Vec<_>>(),
        [RunStatus::Succeeded; 3]
    );
    for step in &record.steps {
        assert!(
            step.final_response
                .as_deref()
                .unwrap()
                .contains("обычный текст"),
            "шаг {}: {:?}",
            step.index,
            step.final_response
        );
    }
    assert_eq!(env.calls().len(), 3);
}

#[test]
fn plain_text_in_project_config_requires_trust() {
    let env = TestEnv::new("plain-trust");
    // Глобальный конфиг принадлежит пользователю: бинарники фейковых агентов
    // задаются там, а проектный конфиг просит только режим совместимости.
    write_json(
        &env.home.join("config.json"),
        &json!({ "providers": fake_providers() }),
    );
    let project = env.project_arg();
    write_project_config(
        &env.project,
        &json!({
            "version": 1,
            "providers": { "codex": { "plain_text": true } }
        }),
    );

    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "codex",
            "--project",
            &project,
            "задача",
            "--json",
        ],
        &[("FAKE_MODE", "plain")],
    );
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let message = stderr(&out);
    assert!(message.contains("Проект не доверен"), "{message}");
    assert!(
        message.contains("providers.codex.plain_text = true"),
        "{message}"
    );
    assert!(message.contains("vynx trust"), "{message}");
    assert!(
        env.calls().is_empty(),
        "неподтверждённый конфиг не запускается"
    );

    // После явного подтверждения тот же конфиг работает.
    env.trust_project();
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "codex",
            "--project",
            &project,
            "задача",
            "--json",
        ],
        &[("FAKE_MODE", "plain")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.status, RunStatus::Succeeded);
    assert!(
        record.steps[0]
            .final_response
            .as_deref()
            .unwrap()
            .contains("обычный текст")
    );
}

#[test]
fn invalid_structured_response_stops_team_chain() {
    let env = TestEnv::new("invalid-chain");
    init_git_repo(&env.project);
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let out = env.run_with_env(
        &["team", "run", "--project", &project, "цепочка", "--json"],
        &[
            ("FAKE_FAIL_PROVIDER", "codex"),
            ("FAKE_FAIL_MODE", "missing"),
        ],
    );
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.status, RunStatus::Failed);
    assert_eq!(record.steps[0].status, RunStatus::Succeeded);
    assert_eq!(record.steps[1].status, RunStatus::Failed);
    assert_eq!(
        record.steps[1].failure_kind,
        Some(vynx_core::FailureKind::InvalidResponse)
    );
    assert!(
        record.steps[1]
            .error
            .as_deref()
            .unwrap()
            .contains("agent_message")
    );
    assert_eq!(record.steps[2].status, RunStatus::Pending);
    assert_eq!(record.steps[2].started_at, None);
    let error = record.error.as_deref().unwrap();
    assert!(error.contains("builder"), "{error}");
    assert!(error.contains("agent_message"), "{error}");
    let providers: Vec<String> = env.calls().iter().map(call_provider).collect();
    assert_eq!(
        providers,
        ["gemini", "codex"],
        "reviewer не должен запускаться после некорректного ответа builder"
    );
}

#[test]
fn incompatible_cli_version_is_reported_before_launch() {
    let env = TestEnv::new("version-check");
    init_git_repo(&env.project);
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let out = env.run_with_env(
        &["doctor", "--project", &project, "--json"],
        &[("FAKE_VERSION", "fake-agent 0.0.1")],
    );
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let statuses = stdout_json(&out);
    for status in statuses.as_array().unwrap() {
        assert_eq!(status["available"], json!(false), "{status}");
        assert_eq!(status["version"], json!("fake-agent 0.0.1"), "{status}");
        let error = status["error"].as_str().unwrap();
        assert!(
            error.contains("ниже минимальной поддерживаемой 0.1.0"),
            "{error}"
        );
        assert!(error.contains("обновите"), "{error}");
    }

    env.clear_calls();
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "codex",
            "--project",
            &project,
            "задача",
            "--json",
        ],
        &[("FAKE_VERSION", "fake-agent 0.0.1")],
    );
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let message = stderr(&out);
    assert!(
        message.contains("ниже минимальной поддерживаемой"),
        "{message}"
    );
    assert!(message.contains("vynx doctor"), "{message}");
    assert!(env.calls().is_empty(), "несовместимый CLI не запускается");

    // Нераспознанная версия не блокирует, но даёт предупреждение.
    let out = env.run_with_env(
        &["doctor", "--project", &project, "--json"],
        &[("FAKE_VERSION", "fake-agent dev")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let statuses = stdout_json(&out);
    for status in statuses.as_array().unwrap() {
        assert_eq!(status["available"], json!(true), "{status}");
        let warning = status["warning"].as_str().unwrap();
        assert!(
            warning.contains("не удалось распознать версию"),
            "{warning}"
        );
        assert!(warning.contains("0.1.0"), "{warning}");
    }
    let out = env.run_with_env(
        &["providers", "--project", &project],
        &[("FAKE_VERSION", "fake-agent dev")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(
        stdout(&out).contains("предупреждение: не удалось распознать версию"),
        "{}",
        stdout(&out)
    );
}

// ---------------------------------------------------------------------------
// team run
// ---------------------------------------------------------------------------

#[test]
fn team_plan_shows_chain_and_availability_without_running() {
    let env = TestEnv::new("team-plan");
    init_git_repo(&env.project);
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    // --- текст ---
    let out = env.run(&["team", "run", "--project", &project, "--plan"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let plan = stdout(&out);
    assert!(plan.contains("План команды"), "{plan}");
    assert!(plan.contains("planner"), "{plan}");
    assert!(plan.contains("builder"), "{plan}");
    assert!(plan.contains("reviewer"), "{plan}");
    assert!(plan.contains("read-only"), "{plan}");
    assert!(plan.contains("workspace-write"), "{plan}");
    assert!(plan.contains("готов ("), "{plan}");
    assert!(plan.contains("vynx team run"), "{plan}");
    assert!(env.calls().is_empty(), "--plan не должен запускать агентов");
    assert!(
        !env.history_dir().exists(),
        "--plan не должен создавать запись в истории"
    );

    // --- JSON ---
    let out = env.run(&["team", "run", "--project", &project, "--plan", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let payload = stdout_json(&out);
    assert_eq!(payload["project"]["name"], json!("project"));
    let steps = payload["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 3);
    assert_eq!(steps[0]["role"], json!("planner"));
    assert_eq!(steps[0]["agent"], json!("gemini"));
    assert_eq!(steps[0]["access"], json!("read-only"));
    assert_eq!(steps[0]["available"], json!(true));
    assert_eq!(steps[1]["role"], json!("builder"));
    assert_eq!(steps[1]["agent"], json!("codex"));
    assert_eq!(steps[1]["access"], json!("workspace-write"));
    assert_eq!(steps[2]["role"], json!("reviewer"));
    assert_eq!(steps[2]["agent"], json!("opencode"));
    assert_eq!(steps[2]["access"], json!("read-only"));
    assert!(steps[0]["version"].as_str().unwrap().contains("fake-agent"));

    // --- часть агентов недоступна: план всё равно показывает, кого не хватает ---
    let mut config = fake_config(json!({}));
    config["providers"]["opencode"]["binary"] =
        json!(env.root.join("нет-opencode").to_string_lossy());
    env.set_project_config(&config);
    let out = env.run(&["team", "run", "--project", &project, "--plan"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let plan = stdout(&out);
    assert!(plan.contains("недоступен:"), "{plan}");
    assert!(plan.contains("Недоступны: OpenCode"), "{plan}");

    let out = env.run(&["team", "run", "--project", &project, "--plan", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let payload = stdout_json(&out);
    let steps = payload["steps"].as_array().unwrap();
    assert_eq!(steps[2]["available"], json!(false));
    assert!(steps[2]["error"].as_str().unwrap().contains("не найдена"));
}

#[test]
fn team_run_executes_chain_and_passes_previous_outputs() {
    let env = TestEnv::new("team-run");
    init_git_repo(&env.project);
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();
    let task = "Добавь ретраи в HTTP-клиент";

    let out = env.run_with_env(
        &["team", "run", "--project", &project, task, "--json"],
        &[
            ("FAKE_WRITE_FILE", "src/retry.rs"),
            ("FAKE_WRITE_CONTENT", "pub fn retry() {}\n"),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);

    assert_eq!(record.kind, RunKind::Team);
    assert_eq!(record.status, RunStatus::Succeeded);
    assert_eq!(record.task, task);
    assert!(record.error.is_none());
    assert_eq!(record.steps.len(), 3);

    let expected = [
        (1usize, "planner", ProviderId::Gemini, AccessMode::ReadOnly),
        (2, "builder", ProviderId::Codex, AccessMode::WorkspaceWrite),
        (3, "reviewer", ProviderId::Opencode, AccessMode::ReadOnly),
    ];
    for (step, (index, role, agent, access)) in record.steps.iter().zip(expected) {
        assert_eq!(step.index, index);
        assert_eq!(step.role, role);
        assert_eq!(step.agent, agent);
        assert_eq!(step.access, access);
        assert_eq!(
            step.status,
            RunStatus::Succeeded,
            "шаг {role}: {:?}",
            step.error
        );
        assert_eq!(step.exit_code, Some(0));
        assert_eq!(step.model, None);
        assert!(step.started_at.is_some());
        assert!(step.finished_at.is_some());
        let expected_log = format!("steps/{index:02}-{role}");
        assert_eq!(step.log_dir.as_deref(), Some(expected_log.as_str()));
        assert!(
            step.prompt.contains(task),
            "в задании шага должна быть задача пользователя"
        );
        assert!(step.final_response.as_deref().unwrap().contains("FAKE"));
    }
    assert!(
        record.steps[0]
            .final_response
            .as_deref()
            .unwrap()
            .contains("FAKE gemini ответ")
    );
    assert!(
        record.steps[1]
            .final_response
            .as_deref()
            .unwrap()
            .contains("FAKE codex ответ")
    );
    assert!(
        record.steps[2]
            .final_response
            .as_deref()
            .unwrap()
            .contains("FAKE opencode ответ")
    );
    assert_eq!(
        record.steps[0].usage.as_ref().unwrap().total_tokens,
        Some(60)
    );
    assert_eq!(
        record.steps[1].usage.as_ref().unwrap().total_tokens,
        Some(120)
    );
    assert_eq!(
        record.steps[2].usage.as_ref().unwrap().total_tokens,
        Some(40)
    );

    // Изменения в рабочей копии: файл создан только шагом builder.
    let changes = record
        .changes
        .as_ref()
        .expect("git-репозиторий должен отслеживаться");
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0].path, "src/retry.rs");
    assert_eq!(changes[0].status, "??");
    assert!(!changes[0].preexisting);
    assert_eq!(
        fs::read_to_string(env.project.join("src").join("retry.rs")).unwrap(),
        "pub fn retry() {}\n"
    );

    // --- какие именно задания получили агенты ---
    let calls = env.calls();
    assert_eq!(calls.len(), 3);
    let providers: Vec<String> = calls.iter().map(call_provider).collect();
    assert_eq!(providers, ["gemini", "codex", "opencode"]);
    for call in &calls {
        assert_same_dir(&call_cwd(call), &env.project);
    }

    // Шаг 1: планировщик получает инструкцию роли и задачу, без предыдущих этапов.
    let plan_args = call_args(&calls[0]);
    assert!(plan_args.contains(&"--approval-mode=plan".to_string()));
    assert!(plan_args.contains(&"--output-format=json".to_string()));
    let planner_prompt = call_prompt(&calls[0]);
    assert!(planner_prompt.contains("Ты — Planner"), "{planner_prompt}");
    assert!(
        planner_prompt.contains("## Задача пользователя"),
        "{planner_prompt}"
    );
    assert!(planner_prompt.contains(task), "{planner_prompt}");
    assert!(
        !planner_prompt.contains("Результаты предыдущих этапов"),
        "{planner_prompt}"
    );

    // Шаг 2: строитель получает задание и итог планировщика.
    let builder_args = call_args(&calls[1]);
    assert_eq!(
        builder_args,
        [
            "exec",
            "--json",
            "--skip-git-repo-check",
            "--sandbox",
            "workspace-write",
            "-"
        ]
    );
    let builder_prompt = call_stdin(&calls[1]);
    assert!(builder_prompt.contains("Ты — Builder"), "{builder_prompt}");
    assert!(builder_prompt.contains(task), "{builder_prompt}");
    assert!(
        builder_prompt.contains("### Шаг 1 · planner · Gemini"),
        "{builder_prompt}"
    );
    assert!(
        builder_prompt.contains("FAKE gemini ответ"),
        "{builder_prompt}"
    );
    assert!(
        !builder_prompt.contains("FAKE codex ответ"),
        "своих прошлых ответов быть не должно"
    );
    assert_eq!(
        record.steps[1].prompt, builder_prompt,
        "сохранённое задание шага совпадает с отправленным"
    );

    // Шаг 3: ревьюер получает оба предыдущих итога и работает в read-only.
    let review_args = call_args(&calls[2]);
    assert!(
        review_args
            .windows(2)
            .any(|pair| pair == ["--agent", "plan"]),
        "{review_args:?}"
    );
    assert!(
        review_args
            .windows(2)
            .any(|pair| pair == ["--format", "json"]),
        "{review_args:?}"
    );
    let review_prompt = call_prompt(&calls[2]);
    assert!(review_prompt.contains("Ты — Reviewer"), "{review_prompt}");
    assert!(review_prompt.contains(task), "{review_prompt}");
    assert!(
        review_prompt.contains("### Шаг 1 · planner · Gemini"),
        "{review_prompt}"
    );
    assert!(
        review_prompt.contains("FAKE gemini ответ"),
        "{review_prompt}"
    );
    assert!(
        review_prompt.contains("### Шаг 2 · builder · Codex"),
        "{review_prompt}"
    );
    assert!(
        review_prompt.contains("FAKE codex ответ"),
        "{review_prompt}"
    );
    assert_eq!(record.steps[2].prompt, review_prompt);

    // --- логи шагов ---
    let run_dir = env.history_dir().join(&record.id);
    for (dir, marker) in [
        ("steps/01-planner", "FAKE gemini ответ"),
        ("steps/02-builder", "FAKE codex ответ"),
        ("steps/03-reviewer", "FAKE opencode ответ"),
    ] {
        let stdout_log = fs::read_to_string(run_dir.join(dir).join("stdout.log")).unwrap();
        assert!(stdout_log.contains(marker), "{dir}: {stdout_log}");
        let stderr_log = fs::read_to_string(run_dir.join(dir).join("stderr.log")).unwrap();
        assert!(stderr_log.contains("fake progress"), "{dir}: {stderr_log}");
    }
    let saved: RunRecord =
        serde_json::from_str(&fs::read_to_string(run_dir.join("run.json")).unwrap()).unwrap();
    assert_eq!(saved.status, RunStatus::Succeeded);
    assert_eq!(saved.steps.len(), 3);
    assert_eq!(
        saved.steps[2].final_response,
        record.steps[2].final_response
    );

    // --- текстовый вывод: отчёт по шагам в stdout, сводка в stderr ---
    env.clear_calls();
    let out = env.run(&["team", "run", "--project", &project, "Короткая задача"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let report = stdout(&out);
    assert!(report.contains("## 1. planner · Gemini"), "{report}");
    assert!(report.contains("## 2. builder · Codex"), "{report}");
    assert!(report.contains("## 3. reviewer · OpenCode"), "{report}");
    assert!(report.contains("FAKE gemini ответ"), "{report}");
    assert!(report.contains("FAKE opencode ответ"), "{report}");
    let summary = stderr(&out);
    assert!(summary.contains("Команда · проект «project»"), "{summary}");
    assert!(summary.contains("Задача: Короткая задача"), "{summary}");
    assert!(summary.contains("Итог команды: успешно за"), "{summary}");
    assert!(
        summary.contains("planner · gemini · read-only · успешно"),
        "{summary}"
    );
    assert!(
        summary.contains("builder · codex · workspace-write · успешно"),
        "{summary}"
    );
    assert!(
        summary.contains("reviewer · opencode · read-only · успешно"),
        "{summary}"
    );
    assert!(summary.contains("Логи и запись запуска:"), "{summary}");

    // --- --quiet: остаётся только отчёт, без хода работы ---
    let out = env.run(&[
        "team",
        "run",
        "--project",
        &project,
        "Тихая задача",
        "--quiet",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(stdout(&out).contains("## 1. planner"), "{}", stdout(&out));
    assert!(!stderr(&out).contains("[gemini]"), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("Итог команды: успешно"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn team_with_custom_roles_and_access_overrides() {
    let env = TestEnv::new("team-custom");
    init_git_repo(&env.project);
    env.set_project_config(&fake_config(json!({
        "team": [
            { "role": "planner", "agent": "gemini" },
            { "role": "builder", "agent": "codex", "access": "read-only" },
            {
                "role": "custom",
                "name": "security",
                "agent": "opencode",
                "instructions": "Проверь изменения на утечки секретов."
            },
            { "role": "fixer", "agent": "codex" },
            { "role": "reviewer", "agent": "gemini", "instructions": "Финальная проверка: коротко." }
        ]
    })));
    let project = env.project_arg();

    // План: доступы по умолчанию для ролей и явное переопределение builder → read-only.
    let out = env.run(&["team", "run", "--project", &project, "--plan", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let payload = stdout_json(&out);
    let steps = payload["steps"].as_array().unwrap();
    let roles: Vec<&str> = steps.iter().map(|s| s["role"].as_str().unwrap()).collect();
    assert_eq!(
        roles,
        ["planner", "builder", "security", "fixer", "reviewer"]
    );
    let agents: Vec<&str> = steps.iter().map(|s| s["agent"].as_str().unwrap()).collect();
    assert_eq!(agents, ["gemini", "codex", "opencode", "codex", "gemini"]);
    let access: Vec<&str> = steps
        .iter()
        .map(|s| s["access"].as_str().unwrap())
        .collect();
    assert_eq!(
        access,
        [
            "read-only",
            "read-only",
            "read-only",
            "workspace-write",
            "read-only"
        ]
    );

    // Запуск: builder в read-only, fixer (workspace-write) меняет файл.
    let out = env.run_with_env(
        &[
            "team",
            "run",
            "--project",
            &project,
            "проверь доступы",
            "--json",
        ],
        &[
            ("FAKE_WRITE_FILE", "fixer.txt"),
            ("FAKE_WRITE_CONTENT", "исправлено\n"),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.status, RunStatus::Succeeded);
    let calls = env.calls();
    let providers: Vec<String> = calls.iter().map(call_provider).collect();
    assert_eq!(
        providers,
        ["gemini", "codex", "opencode", "codex", "gemini"]
    );

    // Custom-роль получает собственную инструкцию и имя.
    let security_prompt = call_prompt(&calls[2]);
    assert!(
        security_prompt.starts_with("Проверь изменения на утечки секретов."),
        "{security_prompt}"
    );
    assert!(
        security_prompt.contains("### Шаг 2 · builder · Codex"),
        "{security_prompt}"
    );
    assert!(
        security_prompt.contains("FAKE codex ответ"),
        "{security_prompt}"
    );
    assert_eq!(record.steps[2].role, "security");
    assert_eq!(
        record.steps[2].log_dir.as_deref(),
        Some("steps/03-security")
    );

    // Fixer получает итоги трёх предыдущих шагов и меняет файл.
    let fixer_prompt = call_stdin(&calls[3]);
    assert!(fixer_prompt.contains("Ты — Fixer"), "{fixer_prompt}");
    assert!(
        fixer_prompt.contains("### Шаг 3 · security · OpenCode"),
        "{fixer_prompt}"
    );
    assert!(
        fixer_prompt.contains("Проверь изменения на утечки секретов."),
        "{fixer_prompt}"
    );
    assert!(
        fixer_prompt.contains("FAKE opencode ответ"),
        "{fixer_prompt}"
    );
    assert_eq!(calls[3]["args"][4], json!("workspace-write"));
    assert_eq!(record.steps[3].access, AccessMode::WorkspaceWrite);

    // Reviewer: своя инструкция вместо встроенной.
    let reviewer_prompt = call_prompt(&calls[4]);
    assert!(
        reviewer_prompt.starts_with("Финальная проверка: коротко."),
        "{reviewer_prompt}"
    );
    assert!(
        !reviewer_prompt.contains("Ты — Reviewer"),
        "{reviewer_prompt}"
    );
    assert!(
        reviewer_prompt.contains("### Шаг 4 · fixer · Codex"),
        "{reviewer_prompt}"
    );

    // В изменениях только файл, созданный fixer-ом: шаги read-only ничего не писали.
    let changes = record.changes.as_ref().unwrap();
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0].path, "fixer.txt");
    assert_eq!(
        fs::read_to_string(env.project.join("fixer.txt")).unwrap(),
        "исправлено\n"
    );
}

#[test]
fn team_stops_on_failed_step_and_marks_rest_pending() {
    let env = TestEnv::new("team-fail");
    init_git_repo(&env.project);
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    // --- квота на шаге builder: reviewer не запускается ---
    let out = env.run_with_env(
        &[
            "team",
            "run",
            "--project",
            &project,
            "сделай фичу",
            "--json",
        ],
        &[("FAKE_FAIL_PROVIDER", "codex"), ("FAKE_FAIL_MODE", "quota")],
    );
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.status, RunStatus::Failed);
    assert!(
        record.error.as_deref().unwrap().contains("шаг 2 (builder)"),
        "{:?}",
        record.error
    );

    assert_eq!(record.steps[0].status, RunStatus::Succeeded);
    assert!(
        record.steps[0]
            .final_response
            .as_deref()
            .unwrap()
            .contains("FAKE gemini ответ")
    );

    let failed = &record.steps[1];
    assert_eq!(failed.status, RunStatus::Failed);
    assert_eq!(failed.exit_code, Some(1));
    assert_eq!(failed.failure_kind, Some(vynx_core::FailureKind::Quota));
    assert!(
        failed
            .hint
            .as_deref()
            .unwrap()
            .contains("не обходит лимиты"),
        "{:?}",
        failed.hint
    );
    assert!(
        failed
            .error
            .as_deref()
            .unwrap()
            .contains("Too Many Requests")
    );
    assert!(failed.final_response.is_none());
    assert!(failed.finished_at.is_some());

    let pending = &record.steps[2];
    assert_eq!(pending.status, RunStatus::Pending);
    assert_eq!(pending.started_at, None);
    assert_eq!(pending.finished_at, None);
    assert_eq!(pending.final_response, None);
    assert_eq!(
        pending.prompt, "",
        "задание для не запускавшегося шага не формируется"
    );
    assert_eq!(pending.log_dir.as_deref(), Some("steps/03-reviewer"));

    let calls = env.calls();
    let providers: Vec<String> = calls.iter().map(call_provider).collect();
    assert_eq!(
        providers,
        ["gemini", "codex"],
        "после сбоя следующие шаги не запускаются"
    );
    let run_dir = env.history_dir().join(&record.id);
    let saved: RunRecord =
        serde_json::from_str(&fs::read_to_string(run_dir.join("run.json")).unwrap()).unwrap();
    assert_eq!(saved.status, RunStatus::Failed);
    assert_eq!(
        saved.steps[1].failure_kind,
        Some(vynx_core::FailureKind::Quota)
    );
    assert_eq!(saved.steps[2].status, RunStatus::Pending);
    assert!(!run_dir.join("steps").join("03-reviewer").exists());
    assert!(!env.project.join("src").exists());

    // --- текстовая сводка по сбою ---
    let out = env.run_with_env(
        &["team", "run", "--project", &project, "ещё раз"],
        &[("FAKE_FAIL_PROVIDER", "gemini"), ("FAKE_FAIL_MODE", "auth")],
    );
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let summary = stderr(&out);
    assert!(summary.contains("Итог команды: ошибка за"), "{summary}");
    assert!(summary.contains("Причина: шаг 1 (planner)"), "{summary}");
    assert!(summary.contains("Подсказка:"), "{summary}");
    assert!(summary.contains("запустите `gemini`"), "{summary}");
    assert!(summary.contains("не запускался"), "{summary}");

    // --- ошибка без классификации на первом шаге ---
    let out = env.run_with_env(
        &[
            "team",
            "run",
            "--project",
            &project,
            "третий прогон",
            "--json",
        ],
        &[
            ("FAKE_FAIL_PROVIDER", "gemini"),
            ("FAKE_FAIL_MODE", "exit1"),
        ],
    );
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.status, RunStatus::Failed);
    assert_eq!(record.steps[0].status, RunStatus::Failed);
    assert_eq!(record.steps[0].failure_kind, None);
    assert_eq!(record.steps[0].hint, None);
    assert!(record.steps[0].error.as_deref().unwrap().contains("boom"));
    assert_eq!(record.steps[1].status, RunStatus::Pending);
    assert_eq!(record.steps[2].status, RunStatus::Pending);
}

#[test]
fn team_preflight_rejects_unavailable_agent_without_creating_run() {
    let env = TestEnv::new("team-preflight");
    let mut config = fake_config(json!({}));
    config["providers"]["opencode"]["binary"] =
        json!(env.root.join("нет-opencode").to_string_lossy());
    env.set_project_config(&config);
    let project = env.project_arg();

    let out = env.run(&["team", "run", "--project", &project, "задача", "--json"]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let message = stderr(&out);
    assert!(message.contains("команда не запущена"), "{message}");
    assert!(message.contains("OpenCode"), "{message}");
    assert!(message.contains("vynx doctor"), "{message}");
    assert!(stdout(&out).is_empty(), "stdout: {}", stdout(&out));
    assert!(
        env.calls().is_empty(),
        "ни один агент не должен запускаться"
    );
    assert!(!env.history_dir().exists(), "запись в истории не создаётся");

    // Даже первая пара доступных агентов не должна запускаться до проверки всех.
    let mut config = fake_config(json!({}));
    config["providers"]["gemini"]["binary"] = json!(env.root.join("нет-gemini").to_string_lossy());
    env.set_project_config(&config);
    let out = env.run(&["team", "run", "--project", &project, "задача"]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(stderr(&out).contains("Gemini"), "{}", stderr(&out));
    assert!(env.calls().is_empty());
}

// ---------------------------------------------------------------------------
// history
// ---------------------------------------------------------------------------

#[test]
fn history_lists_filters_and_shows_runs() {
    let env = TestEnv::new("history");
    init_git_repo(&env.project);
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    // Пустая история.
    let out = env.run(&["history"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(
        stdout(&out).contains("История запусков пуста"),
        "{}",
        stdout(&out)
    );
    let out = env.run(&["history", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert_eq!(stdout_json(&out), json!([]));

    // Одиночный запуск и командный запуск.
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "одиночная задача",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let single = stdout_record(&out);
    let out = env.run(&[
        "team",
        "run",
        "--project",
        &project,
        "--json",
        "командная задача",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let team = stdout_record(&out);
    assert_ne!(single.id, team.id);

    // Список в JSON: обе записи, каждая читается как RunRecord.
    let out = env.run(&["history", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let listed: Vec<RunRecord> = serde_json::from_value(stdout_json(&out)).unwrap();
    assert_eq!(listed.len(), 2);
    let ids: Vec<&str> = listed.iter().map(|r| r.id.as_str()).collect();
    assert!(ids.contains(&single.id.as_str()), "{ids:?}");
    assert!(ids.contains(&team.id.as_str()), "{ids:?}");
    let by_id = |id: &str| listed.iter().find(|r| r.id == id).cloned().unwrap();
    assert_eq!(by_id(&single.id).status, RunStatus::Succeeded);
    assert_eq!(by_id(&single.id).steps.len(), 1);
    assert_eq!(by_id(&team.id).kind, RunKind::Team);
    assert_eq!(by_id(&team.id).steps.len(), 3);
    assert_eq!(
        by_id(&team.id).steps[2].final_response.as_deref(),
        team.steps[2].final_response.as_deref()
    );

    // Лимит.
    let out = env.run(&["history", "--json", "--limit", "1"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert_eq!(stdout_json(&out).as_array().unwrap().len(), 1);

    // Фильтр по проекту: этот проект и чужой.
    let out = env.run(&["history", "--project", &project, "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert_eq!(stdout_json(&out).as_array().unwrap().len(), 2);

    let other = env.root.join("other-project");
    fs::create_dir_all(&other).unwrap();
    let out = env.run(&["history", "--project", &other.to_string_lossy(), "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert_eq!(stdout_json(&out), json!([]));
    let out = env.run(&["history", "--project", &other.to_string_lossy()]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(
        stdout(&out).contains("по фильтру не найдено"),
        "{}",
        stdout(&out)
    );

    // Текстовый список.
    let out = env.run(&["history"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let body = stdout(&out);
    assert!(body.contains("История запусков"), "{body}");
    assert!(body.contains(&single.id), "{body}");
    assert!(body.contains(&team.id), "{body}");
    assert!(body.contains("один агент"), "{body}");
    assert!(body.contains("команда"), "{body}");
    assert!(body.contains("vynx history show"), "{body}");

    // show: текст.
    let out = env.run(&["history", "show", &single.id]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let shown = stdout(&out);
    assert!(shown.contains(&format!("Запуск {}", single.id)), "{shown}");
    assert!(shown.contains("Задача:"), "{shown}");
    assert!(shown.contains("одиночная задача"), "{shown}");
    assert!(shown.contains("Шаги:"), "{shown}");
    assert!(
        shown.contains("1. task · codex · read-only · успешно"),
        "{shown}"
    );
    assert!(shown.contains("Ответы:"), "{shown}");
    assert!(shown.contains("FAKE codex ответ"), "{shown}");
    assert!(shown.contains("Рабочая копия git"), "{shown}");

    // show: JSON совпадает с записью запуска.
    let out = env.run(&["history", "show", &team.id, "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let shown_team: RunRecord = serde_json::from_value(stdout_json(&out)).unwrap();
    assert_eq!(shown_team.id, team.id);
    assert_eq!(shown_team.status, RunStatus::Succeeded);
    assert_eq!(shown_team.steps.len(), 3);
    assert_eq!(
        shown_team.steps[0].final_response,
        team.steps[0].final_response
    );
    assert_eq!(
        shown_team.steps[2].final_response,
        team.steps[2].final_response
    );
    assert_eq!(shown_team.changes, team.changes);

    // show --final: только последний итоговый ответ (для конвейеров).
    let out = env.run(&["history", "show", &team.id, "--final"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert_eq!(
        stdout(&out).trim(),
        team.steps[2].final_response.as_deref().unwrap().trim()
    );
    let out = env.run(&["history", "show", &single.id, "--final"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert_eq!(
        stdout(&out).trim(),
        single.steps[0].final_response.as_deref().unwrap().trim()
    );

    // show: командный запуск в тексте показывает все шаги и ответы.
    let out = env.run(&["history", "show", &team.id]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let shown = stdout(&out);
    assert!(
        shown.contains("1. planner · gemini · read-only · успешно"),
        "{shown}"
    );
    assert!(
        shown.contains("3. reviewer · opencode · read-only · успешно"),
        "{shown}"
    );
    assert!(shown.contains("### Шаг 1 · planner · Gemini"), "{shown}");
    assert!(shown.contains("### Шаг 3 · reviewer · OpenCode"), "{shown}");
    assert!(shown.contains("FAKE gemini ответ"), "{shown}");
    assert!(shown.contains("FAKE opencode ответ"), "{shown}");

    // Ошибки: несуществующий и некорректный идентификатор.
    let out = env.run(&["history", "show", "20990101-000000-abcdef"]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(
        stderr(&out).contains("запуск не найден"),
        "{}",
        stderr(&out)
    );

    let out = env.run(&["history", "show", "../evil", "--json"]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(
        stderr(&out).contains("некорректный идентификатор запуска"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn history_keeps_failed_and_cancelled_free_records_with_logs() {
    let env = TestEnv::new("history-failed");
    init_git_repo(&env.project);
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "codex",
            "--project",
            &project,
            "упадёт",
            "--json",
        ],
        &[("FAKE_MODE", "auth")],
    );
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.status, RunStatus::Failed);

    let out = env.run(&["history", "show", &record.id]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let shown = stdout(&out);
    assert!(shown.contains("статус: ошибка"), "{shown}");
    assert!(shown.contains("Причина:"), "{shown}");
    assert!(
        shown.contains("1. task · codex · read-only · ошибка"),
        "{shown}"
    );
    assert!(shown.contains("подсказка:"), "{shown}");
    assert!(shown.contains("Ответов нет"), "{shown}");

    // Упавший запуск тоже доступен через --json и содержит классификацию.
    let out = env.run(&["history", "show", &record.id, "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let shown: RunRecord = serde_json::from_value(stdout_json(&out)).unwrap();
    assert_eq!(
        shown.steps[0].failure_kind,
        Some(vynx_core::FailureKind::Auth)
    );
    assert!(
        shown.steps[0]
            .hint
            .as_deref()
            .unwrap()
            .contains("codex login")
    );

    // --final для запуска без ответа ничего не печатает, но завершается успешно.
    let out = env.run(&["history", "show", &record.id, "--final"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert_eq!(stdout(&out).trim(), "");
}

// ---------------------------------------------------------------------------
// Отмена через API запуска агента
// ---------------------------------------------------------------------------

#[test]
fn cancel_stops_running_agent_process() {
    let env = TestEnv::new("cancel");
    let log_dir = env.root.join("cancel-logs");
    let config = vynx_core::config::ProviderConfig {
        binary: Some(fake_agent_bin().to_string_lossy().into_owned()),
        model: None,
        // Этот флаг понимает только фейковый агент: он «зависает» на 30 секунд.
        extra_args: vec!["--vynx-fake-sleep".to_string()],
        timeout_secs: None,
        plain_text: false,
    };

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (outcome, elapsed) = runtime.block_on(async {
        let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        let project = env.project.clone();
        let log_dir_for_task = log_dir.clone();
        let started = Instant::now();
        let task = tokio::spawn(async move {
            vynx_agents::run_agent(vynx_agents::AgentRunRequest {
                provider: ProviderId::Codex,
                project,
                prompt: "долгая задача".to_string(),
                access: AccessMode::ReadOnly,
                config,
                model_override: None,
                plain_text: false,
                timeout_secs: 60,
                log_dir: log_dir_for_task,
                cancel: cancel_rx,
                events: None,
            })
            .await
        });

        tokio::time::sleep(Duration::from_millis(500)).await;
        // Агент ещё жив: без отмены он спал бы 30 секунд.
        assert!(
            !task.is_finished(),
            "агент не должен успеть завершиться сам"
        );
        cancel_tx.send(true).unwrap();

        let outcome = task.await.unwrap();
        (outcome, started.elapsed())
    });

    assert_eq!(outcome.status, RunStatus::Cancelled, "{:?}", outcome.error);
    assert!(
        elapsed < Duration::from_secs(10),
        "отмена заняла слишком много времени: {elapsed:?}"
    );
    assert!(outcome.final_response.is_none());
    assert!(outcome.error.is_none());
    assert!(
        log_dir.join("stdout.log").exists() && log_dir.join("stderr.log").exists(),
        "логи шага должны быть записаны даже при отмене"
    );
}

#[test]
fn cancel_kills_agent_process_tree() {
    let env = TestEnv::new("cancel-tree");
    let log_dir = env.root.join("cancel-tree-logs");
    let marker = env.root.join("grandchild.txt");
    let started = env.root.join("grandchild.txt.started");
    let config = vynx_core::config::ProviderConfig {
        binary: Some(fake_agent_bin().to_string_lossy().into_owned()),
        model: None,
        extra_args: vec![
            "--vynx-fake-sleep".to_string(),
            "--vynx-fake-spawn".to_string(),
            marker.to_string_lossy().into_owned(),
            "--vynx-fake-delay-ms".to_string(),
            "1500".to_string(),
        ],
        timeout_secs: None,
        plain_text: false,
    };

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let outcome = runtime.block_on(async {
        let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        let project = env.project.clone();
        let log_dir_for_task = log_dir.clone();
        let task = tokio::spawn(async move {
            vynx_agents::run_agent(vynx_agents::AgentRunRequest {
                provider: ProviderId::Codex,
                project,
                prompt: "долгая задача".to_string(),
                access: AccessMode::ReadOnly,
                config,
                model_override: None,
                plain_text: false,
                timeout_secs: 60,
                log_dir: log_dir_for_task,
                cancel: cancel_rx,
                events: None,
            })
            .await
        });

        // Дожидаемся, пока агент реально запустит фонового потомка.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !started.exists() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(started.exists(), "агент не запустил фонового потомка");
        assert!(
            !task.is_finished(),
            "агент не должен успеть завершиться сам"
        );
        assert!(
            !marker.exists(),
            "потомок ещё не должен успеть записать маркер"
        );

        cancel_tx.send(true).unwrap();
        let outcome = task.await.unwrap();
        // Ждём дольше задержки потомка: если он выжил, маркер появится.
        tokio::time::sleep(Duration::from_millis(1900)).await;
        outcome
    });

    assert_eq!(outcome.status, RunStatus::Cancelled, "{:?}", outcome.error);
    assert!(
        !marker.exists(),
        "фоновый потомок агента должен быть завершён вместе с агентом"
    );
}

#[test]
fn finished_step_kills_lingering_process_tree() {
    let env = TestEnv::new("tree-leftover");
    init_git_repo(&env.project);
    let marker = env.root.join("lingering.txt");
    let started = env.root.join("lingering.txt.started");
    let mut config = fake_config(json!({}));
    config["providers"]["gemini"]["extra_args"] = json!([
        "--vynx-fake-spawn",
        marker.to_string_lossy(),
        "--vynx-fake-delay-ms",
        "1500"
    ]);
    env.set_project_config(&config);
    let project = env.project_arg();

    let out = env.run(&[
        "run",
        "--agent",
        "gemini",
        "--project",
        &project,
        "задача",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(
        started.exists(),
        "агент должен был успеть запустить фонового потомка"
    );
    assert!(!marker.exists(), "потомок не должен успеть записать маркер");

    std::thread::sleep(Duration::from_millis(1900));
    assert!(
        !marker.exists(),
        "фоновый потомок не должен переживать завершение шага"
    );
}

// ---------------------------------------------------------------------------
// 0.3.3: изолированные worktree, параллельные шаги и сведение результатов
// ---------------------------------------------------------------------------

fn git_output(project: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(project)
        .args(args)
        .output()
        .expect("git недоступен");
    assert!(out.status.success(), "git {:?}: {}", args, stderr(&out));
    text(&out.stdout)
}

fn vynx_branches(project: &Path) -> Vec<String> {
    git_output(project, &["branch", "--list", "vynx-*"])
        .lines()
        .map(|line| line.trim().trim_start_matches("* ").trim().to_string())
        .filter(|line| !line.is_empty())
        .collect()
}

fn git_is_clean(project: &Path) -> bool {
    git_output(project, &["status", "--porcelain"])
        .trim()
        .is_empty()
}

fn two_writable_steps_config() -> Value {
    fake_config(json!({
        "team": [
            { "role": "builder", "agent": "codex", "access": "workspace-write" },
            { "role": "reviewer", "agent": "gemini", "access": "workspace-write" },
        ]
    }))
}

#[test]
fn isolated_run_auto_merges_and_records_worktree() {
    let env = TestEnv::new("wt-auto");
    init_git_repo(&env.project);
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let out = env.run_with_env(
        &[
            "run",
            "--project",
            &project,
            "--agent",
            "codex",
            "--access",
            "workspace-write",
            "--isolated",
            "--json",
            "сделать фичу",
        ],
        &[
            ("FAKE_WRITE_FILE", "feature.txt"),
            ("FAKE_WRITE_CONTENT", "из изолированного worktree\n"),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let rec = stdout_record(&out);
    assert_eq!(rec.status, RunStatus::Succeeded);
    assert!(rec.isolated, "запуск должен быть помечен изолированным");
    assert!(!rec.parallel);
    assert!(
        rec.base_commit.is_some(),
        "базовый коммит должен фиксироваться"
    );
    let step = &rec.steps[0];
    assert!(
        step.worktree_path.is_some(),
        "путь worktree должен сохраняться"
    );
    assert!(
        step.worktree_branch.is_some(),
        "ветка шага должна сохраняться"
    );
    assert!(step.commit.is_some(), "изменения должны быть зафиксированы");
    let merge = rec.merge.as_ref().expect("отчёт о сведении обязателен");
    assert_eq!(merge.status, vynx_core::MergeStatus::Merged);
    assert_eq!(merge.steps.len(), 1);
    assert_eq!(merge.steps[0].status, vynx_core::MergeStatus::Merged);
    assert_eq!(
        fs::read_to_string(env.project.join("feature.txt")).unwrap(),
        "из изолированного worktree\n"
    );
    assert!(git_is_clean(&env.project), "проект должен остаться чистым");
    assert!(
        vynx_branches(&env.project).is_empty(),
        "временные ветки должны быть удалены после слияния"
    );
    assert_eq!(
        fs::read_dir(env.home.join("worktrees"))
            .map(|d| d.flatten().count())
            .unwrap_or(0),
        0,
        "временные worktree должны быть удалены"
    );

    let show = env.run(&["history", "show", &rec.id, "--diff"]);
    assert_eq!(show.status.code(), Some(0), "{}", describe(&show));
    let shown = stdout(&show);
    assert!(shown.contains("ветка "), "{shown}");
    assert!(shown.contains("feature.txt"), "{shown}");
    assert!(shown.contains("Сведение результатов"), "{shown}");
}

#[test]
fn isolated_run_manual_keeps_branch_and_none_discards_changes() {
    for (strategy, keep_branch) in [("manual", true), ("none", false)] {
        let env = TestEnv::new(&format!("wt-{strategy}"));
        init_git_repo(&env.project);
        env.set_project_config(&fake_config(json!({})));
        let project = env.project_arg();

        let out = env.run_with_env(
            &[
                "run",
                "--project",
                &project,
                "--agent",
                "codex",
                "--access",
                "workspace-write",
                "--isolated",
                "--merge",
                strategy,
                "--json",
                "задача",
            ],
            &[
                ("FAKE_WRITE_FILE", "draft.txt"),
                ("FAKE_WRITE_CONTENT", "черновик\n"),
            ],
        );
        assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
        let rec = stdout_record(&out);
        let merge = rec.merge.as_ref().unwrap();
        if keep_branch {
            assert_eq!(merge.status, vynx_core::MergeStatus::Manual);
            assert_eq!(merge.steps[0].status, vynx_core::MergeStatus::Manual);
        } else {
            assert_eq!(merge.status, vynx_core::MergeStatus::Skipped);
            assert_eq!(merge.steps[0].status, vynx_core::MergeStatus::Skipped);
        }
        assert!(
            !env.project.join("draft.txt").exists(),
            "изменения не должны попасть в проект при стратегии {strategy}"
        );
        assert!(git_is_clean(&env.project));
        assert_eq!(
            vynx_branches(&env.project).len() == 1,
            keep_branch,
            "ветка должна {}при стратегии {strategy}",
            if keep_branch {
                "сохраняться"
            } else {
                "удаляться"
            }
        );
    }
}

#[test]
fn isolated_run_refuses_dirty_tree_and_missing_git_without_history() {
    // Грязная рабочая копия.
    let dirty = TestEnv::new("wt-dirty");
    init_git_repo(&dirty.project);
    dirty.set_project_config(&fake_config(json!({})));
    fs::write(dirty.project.join("main.txt"), "грязное изменение\n").unwrap();
    let out = dirty.run(&[
        "run",
        "--project",
        &dirty.project_arg(),
        "--agent",
        "codex",
        "--isolated",
        "задача",
    ]);
    assert_ne!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(
        stderr(&out).contains("незакоммиченные изменения"),
        "должно быть объяснение про незакоммиченные изменения:\n{}",
        describe(&out)
    );
    assert_eq!(count_run_dirs(&dirty), 0, "история не должна создаваться");

    // Папка вообще не git-репозиторий.
    let no_git = TestEnv::new("wt-nogit");
    no_git.set_project_config(&fake_config(json!({})));
    let out = no_git.run(&[
        "run",
        "--project",
        &no_git.project_arg(),
        "--agent",
        "codex",
        "--isolated",
        "задача",
    ]);
    assert_ne!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(
        stderr(&out).contains("git"),
        "должно быть объяснение про отсутствие git:\n{}",
        describe(&out)
    );
    assert_eq!(count_run_dirs(&no_git), 0, "история не должна создаваться");
}

#[test]
fn team_parallel_runs_in_separate_worktrees_and_merges_both() {
    let env = TestEnv::new("wt-parallel");
    init_git_repo(&env.project);
    env.set_project_config(&two_writable_steps_config());
    let project = env.project_arg();

    let out = env.run_with_env(
        &[
            "team",
            "run",
            "--project",
            &project,
            "--parallel",
            "--jobs",
            "2",
            "--json",
            "независимые задачи",
        ],
        &[
            ("FAKE_WRITE_FILE_CODEX", "codex.txt"),
            ("FAKE_WRITE_CONTENT_CODEX", "от codex\n"),
            ("FAKE_WRITE_FILE_GEMINI", "gemini.txt"),
            ("FAKE_WRITE_CONTENT_GEMINI", "от gemini\n"),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let rec = stdout_record(&out);
    assert_eq!(rec.status, RunStatus::Succeeded);
    assert!(rec.parallel && rec.isolated);
    assert_eq!(rec.steps.len(), 2);
    let merge = rec.merge.as_ref().unwrap();
    assert_eq!(merge.status, vynx_core::MergeStatus::Merged);
    assert!(
        merge
            .steps
            .iter()
            .all(|s| s.status == vynx_core::MergeStatus::Merged)
    );

    // Каждый шаг работал в своём worktree, отличном от проекта.
    let cwds: Vec<PathBuf> = env.calls().iter().map(call_cwd).collect();
    assert_eq!(cwds.len(), 2, "каждый агент должен быть вызван один раз");
    assert_ne!(cwds[0], cwds[1], "worktree шагов должны быть разными");
    let project_canon =
        vynx_core::worktree::strip_verbatim_prefix(&fs::canonicalize(&env.project).unwrap());
    let mut expected: Vec<PathBuf> = rec
        .steps
        .iter()
        .map(|s| {
            vynx_core::worktree::strip_verbatim_prefix(Path::new(
                s.worktree_path.as_deref().unwrap(),
            ))
        })
        .collect();
    let mut actual: Vec<PathBuf> = cwds
        .iter()
        .map(|cwd| vynx_core::worktree::strip_verbatim_prefix(cwd))
        .collect();
    expected.sort();
    actual.sort();
    assert_eq!(
        actual, expected,
        "агенты должны работать в записанных worktree"
    );
    for cwd in &actual {
        assert_ne!(
            cwd, &project_canon,
            "агент не должен работать прямо в проекте"
        );
        assert!(
            cwd.starts_with(env.home.join("worktrees")),
            "worktree должен находиться в VYNX_HOME/worktrees: {}",
            cwd.display()
        );
    }

    assert_eq!(
        fs::read_to_string(env.project.join("codex.txt")).unwrap(),
        "от codex\n"
    );
    assert_eq!(
        fs::read_to_string(env.project.join("gemini.txt")).unwrap(),
        "от gemini\n"
    );
    assert!(git_is_clean(&env.project));
    assert!(vynx_branches(&env.project).is_empty());
}

#[test]
fn team_parallel_conflicting_changes_reports_conflict_and_keeps_branch() {
    let env = TestEnv::new("wt-conflict");
    init_git_repo(&env.project);
    env.set_project_config(&two_writable_steps_config());
    let project = env.project_arg();

    let out = env.run_with_env(
        &[
            "team",
            "run",
            "--project",
            &project,
            "--parallel",
            "--json",
            "общий файл",
        ],
        &[
            ("FAKE_WRITE_FILE_CODEX", "shared.txt"),
            ("FAKE_WRITE_CONTENT_CODEX", "версия codex\n"),
            ("FAKE_WRITE_FILE_GEMINI", "shared.txt"),
            ("FAKE_WRITE_CONTENT_GEMINI", "версия gemini\n"),
        ],
    );
    assert_ne!(out.status.code(), Some(0), "{}", describe(&out));
    let rec = stdout_record(&out);
    assert_eq!(rec.status, RunStatus::Failed);
    let merge = rec.merge.as_ref().expect("отчёт о сведении обязателен");
    assert_eq!(merge.status, vynx_core::MergeStatus::Conflict);
    assert!(
        merge.conflicts.iter().any(|c| c == "shared.txt"),
        "в отчёте должен быть конфликтный файл: {:?}",
        merge.conflicts
    );
    assert!(
        merge
            .steps
            .iter()
            .any(|s| s.status == vynx_core::MergeStatus::Merged)
    );
    assert!(
        merge
            .steps
            .iter()
            .any(|s| s.status == vynx_core::MergeStatus::Conflict)
    );
    // Первый шаг влился чисто, второй дал конфликт и был отменён:
    // проект остаётся на версии первого шага, без незавершённого слияния.
    assert_eq!(
        fs::read_to_string(env.project.join("shared.txt")).unwrap(),
        "версия codex\n"
    );
    assert!(
        git_is_clean(&env.project),
        "проект должен быть восстановлен в чистое состояние"
    );
    let branches = vynx_branches(&env.project);
    assert_eq!(
        branches.len(),
        1,
        "ветка с конфликтом должна сохраниться: {branches:?}"
    );

    let show = env.run(&["history", "show", &rec.id, "--diff"]);
    assert_eq!(show.status.code(), Some(0), "{}", describe(&show));
    let shown = stdout(&show);
    assert!(shown.contains("конфликт"), "{shown}");
    assert!(shown.contains("shared.txt"), "{shown}");
}

#[test]
fn team_parallel_one_failing_step_does_not_block_other() {
    let env = TestEnv::new("wt-one-fails");
    init_git_repo(&env.project);
    env.set_project_config(&two_writable_steps_config());
    let project = env.project_arg();

    let out = env.run_with_env(
        &[
            "team",
            "run",
            "--project",
            &project,
            "--parallel",
            "--json",
            "два шага",
        ],
        &[
            ("FAKE_WRITE_FILE_CODEX", "ok.txt"),
            ("FAKE_WRITE_CONTENT_CODEX", "успешно\n"),
            ("FAKE_FAIL_PROVIDER", "gemini"),
            ("FAKE_FAIL_MODE", "exit1"),
        ],
    );
    assert_ne!(out.status.code(), Some(0), "{}", describe(&out));
    let rec = stdout_record(&out);
    assert_eq!(rec.status, RunStatus::Failed);
    assert_eq!(rec.steps[0].status, RunStatus::Succeeded);
    assert_eq!(rec.steps[1].status, RunStatus::Failed);
    assert_eq!(
        fs::read_to_string(env.project.join("ok.txt")).unwrap(),
        "успешно\n"
    );
    assert!(git_is_clean(&env.project));
    assert!(vynx_branches(&env.project).is_empty());
}

#[test]
fn team_parallel_cancel_mid_run_cleans_worktrees() {
    let env = TestEnv::new("wt-cancel");
    init_git_repo(&env.project);
    env.set_project_config(&two_writable_steps_config());

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let project = env.project.clone();
    let (record, elapsed) = runtime.block_on(async {
        let configs = {
            let mut map = std::collections::BTreeMap::new();
            for provider in vynx_core::ProviderId::ALL {
                map.insert(
                    provider,
                    vynx_core::config::ProviderConfig {
                        binary: Some(fake_agent_bin().to_string_lossy().into_owned()),
                        model: None,
                        extra_args: vec!["--vynx-fake-sleep".to_string()],
                        timeout_secs: None,
                        plain_text: false,
                    },
                );
            }
            map
        };
        let cfg = vynx_core::config::load_project_config(&project).unwrap();
        let team = cfg.effective_team();
        let store = vynx_core::RunStore::from_env();
        let before = vynx_core::git::snapshot(&project);
        let steps = team
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let mut st = vynx_core::StepRecord::new_pending(
                    i + 1,
                    s.effective_name(),
                    s.agent,
                    s.effective_access(),
                    None,
                );
                st.log_dir = Some(format!("steps/{:02}", i + 1));
                st
            })
            .collect();
        let mut record = vynx_core::RunRecord::new_pending(
            vynx_core::new_run_id(),
            vynx_core::RunKind::Team,
            "долгая параллельная задача".into(),
            vynx_core::ProjectRef {
                name: "test".into(),
                path: project.to_string_lossy().into_owned(),
            },
            before.branch.clone(),
            steps,
        );
        store.create(&record).unwrap();
        let started = Instant::now();
        let task = tokio::spawn(async move {
            vynx_engine::Execution {
                project: &project,
                configs: &configs,
                team: Some(&team),
                timeout: None,
                plain_text: false,
                cancel: cancel_rx,
                cancel_step: None,
                events: None,
                isolated: false,
                parallel: true,
                jobs: 2,
                merge: vynx_core::MergeStrategy::Auto,
            }
            .execute(&mut record, &store, &before, |_| {}, |_| {})
            .await
            .unwrap();
            record
        });
        tokio::time::sleep(Duration::from_millis(900)).await;
        assert!(!task.is_finished(), "шаги должны ещё выполняться");
        cancel_tx.send(true).unwrap();
        let record = task.await.unwrap();
        (record, started.elapsed())
    });
    assert!(
        elapsed < Duration::from_secs(12),
        "отмена заняла слишком долго: {elapsed:?}"
    );
    assert_eq!(record.status, RunStatus::Cancelled);
    assert!(
        record
            .steps
            .iter()
            .all(|s| s.status == RunStatus::Cancelled)
    );
    assert!(git_is_clean(&env.project));
    assert!(vynx_branches(&env.project).is_empty());
}

#[test]
fn team_parallel_cancel_single_step_lets_other_finish() {
    let env = TestEnv::new("wt-step-cancel");
    init_git_repo(&env.project);
    env.set_project_config(&two_writable_steps_config());
    // Движок вызывается напрямую (не через CLI), поэтому переменные агента
    // задаём в процессе теста. CLI-тесты их явно очищают в base_command.
    unsafe { std::env::set_var("FAKE_WRITE_FILE_GEMINI", "gemini.txt") };

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let (step_cancel_tx, step_cancel_rx) = tokio::sync::watch::channel(None);
    let project = env.project.clone();
    let record = runtime.block_on(async {
        let mut configs = std::collections::BTreeMap::new();
        for provider in vynx_core::ProviderId::ALL {
            let extra_args = if provider == vynx_core::ProviderId::Codex {
                vec!["--vynx-fake-sleep".to_string()]
            } else {
                Vec::new()
            };
            configs.insert(
                provider,
                vynx_core::config::ProviderConfig {
                    binary: Some(fake_agent_bin().to_string_lossy().into_owned()),
                    model: None,
                    extra_args,
                    timeout_secs: None,
                    plain_text: false,
                },
            );
        }
        let cfg = vynx_core::config::load_project_config(&project).unwrap();
        let team = cfg.effective_team();
        let store = vynx_core::RunStore::from_env();
        let before = vynx_core::git::snapshot(&project);
        let steps = team
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let mut st = vynx_core::StepRecord::new_pending(
                    i + 1,
                    s.effective_name(),
                    s.agent,
                    s.effective_access(),
                    None,
                );
                st.log_dir = Some(format!("steps/{:02}", i + 1));
                st
            })
            .collect();
        let mut record = vynx_core::RunRecord::new_pending(
            vynx_core::new_run_id(),
            vynx_core::RunKind::Team,
            "отменить один шаг".into(),
            vynx_core::ProjectRef {
                name: "test".into(),
                path: project.to_string_lossy().into_owned(),
            },
            before.branch.clone(),
            steps,
        );
        store.create(&record).unwrap();
        let task = tokio::spawn(async move {
            vynx_engine::Execution {
                project: &project,
                configs: &configs,
                team: Some(&team),
                timeout: None,
                plain_text: false,
                cancel: cancel_rx,
                cancel_step: Some(step_cancel_rx),
                events: None,
                isolated: false,
                parallel: true,
                jobs: 2,
                merge: vynx_core::MergeStrategy::Auto,
            }
            .execute(&mut record, &store, &before, |_| {}, |_| {})
            .await
            .unwrap();
            record
        });
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert!(!task.is_finished(), "шаги должны ещё выполняться");
        step_cancel_tx.send(Some(1)).unwrap();
        let record = task.await.unwrap();
        let _ = cancel_tx;
        record
    });

    assert_eq!(record.steps[0].status, RunStatus::Cancelled);
    assert_eq!(record.steps[1].status, RunStatus::Succeeded);
    assert_eq!(record.status, RunStatus::Cancelled);
    let merge = record.merge.as_ref().unwrap();
    assert_eq!(merge.status, vynx_core::MergeStatus::Merged);
    assert_eq!(merge.steps[0].status, vynx_core::MergeStatus::Skipped);
    assert_eq!(merge.steps[1].status, vynx_core::MergeStatus::Merged);
    assert!(env.project.join("gemini.txt").exists());
    assert!(git_is_clean(&env.project));
    assert!(vynx_branches(&env.project).is_empty());
    unsafe { std::env::remove_var("FAKE_WRITE_FILE_GEMINI") };
}

#[test]
fn worktrees_prune_removes_orphaned_directories() {
    let env = TestEnv::new("wt-prune");
    init_git_repo(&env.project);
    env.set_project_config(&fake_config(json!({})));

    let orphan = env
        .home
        .join("worktrees")
        .join("orphan-run-000001")
        .join("01-builder-orphan");
    fs::create_dir_all(&orphan).unwrap();
    fs::write(orphan.join("stale.txt"), "осиротевший worktree\n").unwrap();

    let out = env.run(&["worktrees", "prune", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let value = stdout_json(&out);
    let removed = value["removed"].as_array().unwrap();
    assert!(
        removed
            .iter()
            .any(|p| p.as_str().unwrap().contains("orphan-run-000001")),
        "осиротевший worktree должен быть удалён: {value}"
    );
    assert!(!orphan.exists());
}
