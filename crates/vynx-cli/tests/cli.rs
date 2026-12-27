//! Integration tests for the `vynx` CLI using a real child process.
//!
//! `<workspace root>/tests/fixtures/fake_agent.rs` is compiled via `rustc` into
//! a temporary directory and used as the agent binary. Each test runs with its
//! own `VYNX_HOME` and project directory, so tests do not depend on real
//! installed CLIs and never touch the user's real history.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use vynx_core::{AccessMode, ProviderId, RunKind, RunRecord, RunStatus};

// ---------------------------------------------------------------------------
// Building the fake agent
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
            .expect("failed to run rustc to build fake_agent");
        assert!(
            output.status.success(),
            "rustc failed to build fake_agent:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        exe
    })
}

// ---------------------------------------------------------------------------
// Test environment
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
            .env_remove("FAKE_WRITE_FILE_ANTIGRAVITY")
            .env_remove("FAKE_WRITE_CONTENT_ANTIGRAVITY")
            .env_remove("FAKE_WRITE_FILE_OPENCODE")
            .env_remove("FAKE_WRITE_CONTENT_OPENCODE")
            .env_remove("FAKE_SLEEP_MS")
            .env_remove("FAKE_SLEEP_CODEX_MS")
            .env_remove("FAKE_SLEEP_ANTIGRAVITY_MS")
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
                let mut child = cmd.spawn().expect("failed to spawn vynx");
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
                .map(|line| serde_json::from_str(line).expect("fake-log line is not JSON"))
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

    /// Grant trust to the project with its current permissions.
    fn trust_project(&self) {
        let out = self.run(&["trust", "--project", &self.project_arg(), "--grant"]);
        assert_eq!(
            out.status.code(),
            Some(0),
            "failed to grant trust to the project:\n{}",
            describe(&out)
        );
    }

    /// Write the project config and grant its permissions.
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
// Helpers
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
        "exit code: {:?}\n--- stdout ---\n{}\n--- stderr ---\n{}",
        out.status.code(),
        stdout(out),
        stderr(out)
    )
}

fn stdout_json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|err| panic!("stdout is not JSON ({err}):\n{}", describe(out)))
}

fn stdout_record(out: &Output) -> RunRecord {
    serde_json::from_value::<RunRecord>(stdout_json(out))
        .unwrap_or_else(|err| panic!("stdout is not a RunRecord ({err}):\n{}", describe(out)))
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
    let mut map = serde_json::Map::new();
    for provider in ProviderId::ALL {
        map.insert(provider.as_str().to_string(), json!({ "binary": fake }));
    }
    Value::Object(map)
}

/// Project config with fake agents and extra fields.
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
    let mut map = serde_json::Map::new();
    for provider in ProviderId::ALL {
        map.insert(provider.as_str().to_string(), json!({ "binary": missing }));
    }
    json!({
        "version": 1,
        "providers": Value::Object(map),
    })
}

fn git(project: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(project)
        .args(args)
        .output()
        .expect("git is unavailable");
    assert!(
        out.status.success(),
        "git {:?} failed:\n{}",
        args,
        stderr(&out)
    );
}

/// Initialize a git repository with one commit and `.gitignore` for `.vynx/`.
fn init_git_repo(project: &Path) {
    git(project, &["init", "-q"]);
    git(project, &["config", "user.email", "test@example.com"]);
    git(project, &["config", "user.name", "VYNX Test"]);
    git(project, &["config", "core.autocrlf", "false"]);
    fs::write(project.join(".gitignore"), ".vynx/\n").unwrap();
    fs::write(project.join("main.txt"), "initial content\n").unwrap();
    git(project, &["add", "."]);
    git(project, &["commit", "-q", "-m", "init"]);
}

fn call_args(call: &Value) -> Vec<String> {
    call["args"]
        .as_array()
        .expect("fake-log entry missing args")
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

/// Task text actually received by the fake agent.
fn call_prompt(call: &Value) -> String {
    let args = call_args(call);
    match call_provider(call).as_str() {
        "codex" => call_stdin(call),
        "antigravity" => args
            .windows(2)
            .find_map(|pair| (pair[0] == "-p").then(|| pair[1].clone()))
            .expect("antigravity should receive -p <prompt>"),
        "opencode" => {
            let sep = args
                .iter()
                .position(|arg| arg == "--")
                .expect("opencode should receive the -- separator");
            args[sep + 1..].join(" ")
        }
        other => panic!("unknown provider in fake-log: {other}"),
    }
}

fn call_cwd(call: &Value) -> PathBuf {
    PathBuf::from(call["cwd"].as_str().expect("fake-log entry missing cwd"))
}

fn assert_same_dir(actual: &Path, expected: &Path) {
    let actual = fs::canonicalize(actual)
        .unwrap_or_else(|err| panic!("failed to canonicalize {}: {err}", actual.display()));
    let expected = fs::canonicalize(expected).unwrap();
    assert_eq!(
        actual, expected,
        "agent working directory should be the project directory"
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
        .expect("doctor --json should return an array");
    let expected_count = ProviderId::ALL.len();
    assert_eq!(list.len(), expected_count);
    let providers: Vec<&str> = list
        .iter()
        .map(|s| s["provider"].as_str().unwrap())
        .collect();
    let expected_providers: Vec<&str> = ProviderId::ALL.iter().map(|p| p.as_str()).collect();
    assert_eq!(providers, expected_providers);
    for status in list {
        assert_eq!(status["available"], json!(true), "{status}");
        let version = status["version"].as_str().unwrap();
        assert!(version.contains("fake-agent 2.0.0"), "version: {version}");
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
    assert!(hint_by_provider[1].1.contains("agy login"));
    assert!(hint_by_provider[2].1.contains("opencode auth login"));
    assert!(hint_by_provider[3].1.contains("claude login"));
    assert!(hint_by_provider[4].1.contains("codebuddy login"));

    // --- doctor (text) ---
    let out = env.run(&["doctor", "--project", &project]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let body = stdout(&out);
    assert!(body.contains("VYNX doctor"), "{body}");
    assert_eq!(body.matches("[ok]").count(), expected_count, "{body}");
    assert!(body.contains("Codex"), "{body}");
    assert!(body.contains("Ready to work"), "{body}");
    assert!(body.contains("codex login"), "{body}");

    // --- providers --json and text ---
    let out = env.run(&["providers", "--project", &project, "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let statuses = stdout_json(&out);
    assert_eq!(statuses.as_array().unwrap().len(), expected_count);

    let out = env.run(&["providers", "--project", &project]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let body = stdout(&out);
    for p in ProviderId::ALL {
        assert!(body.contains(&format!("[ok] {}", p.as_str())), "{body}");
    }
    assert!(
        env.calls().is_empty(),
        "doctor/providers should not launch agents"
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
            status["error"].as_str().unwrap().contains("not found"),
            "{status}"
        );
    }

    let out = env.run(&["doctor", "--project", &project]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let body = stdout(&out);
    assert!(body.contains("No agents available"), "{body}");
    assert_eq!(
        body.matches("[--]").count(),
        ProviderId::ALL.len(),
        "{body}"
    );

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
        stdout(&out).contains("Created project settings"),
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
        .expect("template should include a team");
    assert_eq!(team.len(), 3);
    assert_eq!(team[0]["role"], json!("planner"));
    assert_eq!(team[0]["agent"], json!("antigravity"));
    assert_eq!(team[0]["access"], json!("read-only"));
    assert_eq!(team[1]["role"], json!("builder"));
    assert_eq!(team[1]["agent"], json!("codex"));
    assert_eq!(team[1]["access"], json!("workspace-write"));
    assert_eq!(team[2]["role"], json!("reviewer"));
    assert_eq!(team[2]["agent"], json!("opencode"));
    assert_eq!(team[2]["access"], json!("read-only"));
    for provider in ["codex", "antigravity", "opencode"] {
        assert!(
            saved["providers"].get(provider).is_some(),
            "missing providers.{provider}"
        );
    }

    // User edited something — re-running init without --force should not overwrite.
    let mut edited = saved.clone();
    edited["name"] = json!("my-project");
    write_json(&config_path, &edited);

    let out = env.run(&["init", "--project", &project]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(stderr(&out).contains("already exist"), "{}", stderr(&out));
    let unchanged: Value =
        serde_json::from_str(&fs::read_to_string(&config_path).unwrap()).unwrap();
    assert_eq!(unchanged["name"], json!("my-project"));

    // With --force, the template is overwritten.
    let out = env.run(&["init", "--project", &project, "--force"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let reset: Value = serde_json::from_str(&fs::read_to_string(&config_path).unwrap()).unwrap();
    assert!(reset.get("name").is_none());

    // Non-existent project directory.
    let missing = env.root.join("no-such-project");
    let out = env.run(&["init", "--project", &missing.to_string_lossy()]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(
        stderr(&out).contains("project not found"),
        "{}",
        stderr(&out)
    );
}

// ---------------------------------------------------------------------------
// run — single agent
// ---------------------------------------------------------------------------

#[test]
fn run_single_codex_read_only_then_workspace_write() {
    let env = TestEnv::new("run-single");
    init_git_repo(&env.project);
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    // --- read-only: changes nothing, writes history and logs ---
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "codex",
            "--project",
            &project,
            "fix the bug",
            "--json",
        ],
        &[("FAKE_WRITE_FILE", "new_file.txt")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);

    assert_eq!(record.kind, RunKind::Single);
    assert_eq!(record.status, RunStatus::Succeeded);
    assert_eq!(record.task, "fix the bug");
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
    assert!(response.contains("FAKE codex response"), "{response}");
    assert!(response.contains("fix the bug"), "{response}");
    let usage = step.usage.as_ref().unwrap();
    assert_eq!(usage.input_tokens, Some(100));
    assert_eq!(usage.output_tokens, Some(20));
    assert_eq!(usage.total_tokens, Some(120));
    assert_eq!(usage.cached_input_tokens, Some(10));
    assert_eq!(
        record.changes,
        Some(vec![]),
        "read-only does not modify files"
    );
    assert!(!env.project.join("new_file.txt").exists());

    // History and logs.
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
    assert!(stdout_log.contains("FAKE codex response"), "{stdout_log}");
    let stderr_log =
        fs::read_to_string(run_dir.join("steps").join("01-task").join("stderr.log")).unwrap();
    assert!(
        stderr_log.contains("\"--sandbox\" \"read-only\""),
        "{stderr_log}"
    );

    // Arguments and stdin received by the agent.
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
    assert_eq!(call_stdin(call), "fix the bug");
    assert_same_dir(&call_cwd(call), &env.project);

    // --- workspace-write + --model: agent modifies file, changes are recorded ---
    env.clear_calls();
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "codex",
            "--project",
            &project,
            "add a file",
            "--access",
            "workspace-write",
            "--model",
            "gpt-test",
            "--json",
        ],
        &[
            ("FAKE_WRITE_FILE", "new_file.txt"),
            ("FAKE_WRITE_CONTENT", "agent content\n"),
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
        .expect("changes should be tracked in a git repository");
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0].path, "new_file.txt");
    assert_eq!(changes[0].status, "??");
    assert!(!changes[0].preexisting);
    assert_eq!(
        fs::read_to_string(env.project.join("new_file.txt")).unwrap(),
        "agent content\n"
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
    assert_eq!(call_stdin(&calls[0]), "add a file");

    // Without --json: final response on stdout, summary on stderr.
    env.clear_calls();
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "third run",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(
        stdout(&out).starts_with("FAKE codex response"),
        "{}",
        stdout(&out)
    );
    let progress = stderr(&out);
    assert!(progress.contains("Agent: Codex"), "{progress}");
    assert!(progress.contains("read-only"), "{progress}");
    assert!(progress.contains("Done in"), "{progress}");
    assert!(progress.contains("[codex]"), "{progress}");
    assert!(progress.contains("Logs and run record:"), "{progress}");
    // new_file.txt remains from the previous run, but was not modified in this run:
    // the before/after SHA-256 snapshots match, so no changes are reported for this run.
    assert!(
        progress.contains("Git working tree: no changes after the run."),
        "{progress}"
    );
    assert!(!progress.contains("?? new_file.txt"), "{progress}");

    // --quiet: no progress output, only summary.
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "quiet run",
        "--quiet",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(
        stdout(&out).contains("FAKE codex response"),
        "{}",
        stdout(&out)
    );
    assert!(!stderr(&out).contains("[codex]"), "{}", stderr(&out));
    assert!(stderr(&out).contains("Done"), "{}", stderr(&out));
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
        "task without git",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(
        stdout(&out).contains("FAKE codex response"),
        "{}",
        stdout(&out)
    );
    assert!(
        stderr(&out).contains("changes were not tracked"),
        "{}",
        stderr(&out)
    );

    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "task without git",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert!(
        record.changes.is_none(),
        "changes are not tracked outside git"
    );
}

#[test]
fn run_task_sources_stdin_task_file_and_validation() {
    let env = TestEnv::new("run-tasks");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    // Task from stdin.
    let out = env.run_with_stdin(
        &[
            "run",
            "--agent",
            "antigravity",
            "--project",
            &project,
            "--json",
        ],
        "  task from stdin\n",
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.task, "task from stdin");
    assert_eq!(record.steps[0].agent, ProviderId::Antigravity);
    assert!(
        record.steps[0]
            .final_response
            .as_deref()
            .unwrap()
            .contains("task from stdin")
    );
    let calls = env.calls();
    assert_eq!(calls.len(), 1);
    let prompt = call_prompt(&calls[0]);
    assert!(prompt.ends_with("task from stdin"), "{prompt}");
    assert!(
        call_args(&calls[0])
            .windows(2)
            .any(|p| p == ["--mode", "plan"])
    );
    assert!(
        call_args(&calls[0])
            .windows(2)
            .any(|p| p == ["--output-format", "json"])
    );

    // Task from --task-file.
    env.clear_calls();
    let task_file = env.root.join("task file.txt");
    fs::write(&task_file, "task from file\nsecond line\n").unwrap();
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
    assert_eq!(record.task, "task from file\nsecond line");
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
            "task from file\nsecond line"
        ]
    );
    let response = record.steps[0].final_response.as_deref().unwrap();
    assert!(response.contains("task from file"), "{response}");
    assert!(record.steps[0].usage.as_ref().unwrap().total_tokens == Some(40));

    // Task from --prompt.
    env.clear_calls();
    let out = env.run(&[
        "run",
        "--agent",
        "antigravity",
        "--project",
        &project,
        "--prompt",
        "task from --prompt",
        "--quiet",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert_eq!(env.calls().len(), 1);
    assert!(call_prompt(&env.calls()[0]).ends_with("task from --prompt"));

    // No task (stdin is empty): no history record is created.
    env.clear_calls();
    let runs_before = count_run_dirs(&env);
    let out = env.run(&["run", "--agent", "codex", "--project", &project]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(
        stderr(&out).contains("task text is empty"),
        "{}",
        stderr(&out)
    );
    assert!(
        env.calls().is_empty(),
        "agent should not launch without a task"
    );
    assert_eq!(
        count_run_dirs(&env),
        runs_before,
        "no history record should be created without a task"
    );

    // Whitespace-only task.
    let out = env.run(&["run", "--agent", "codex", "--project", &project, "   "]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(
        stderr(&out).contains("task text is empty"),
        "{}",
        stderr(&out)
    );

    // Empty --model.
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "task",
        "--model=",
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(
        stderr(&out).contains("--model cannot be empty"),
        "{}",
        stderr(&out)
    );
    assert!(env.calls().is_empty());

    // Non-existent project.
    let missing = env.root.join("no-such-project");
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &missing.to_string_lossy(),
        "task",
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(
        stderr(&out).contains("project not found"),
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
        "task",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let message = stderr(&out);
    assert!(message.contains("currently unavailable"), "{message}");
    assert!(message.contains("not found"), "{message}");
    assert!(message.contains("vynx doctor"), "{message}");
    assert!(
        stdout(&out).is_empty(),
        "stdout should stay clean in JSON mode: {}",
        stdout(&out)
    );
    assert!(
        !env.history_dir().exists(),
        "unavailable agent should not create a history record"
    );
}

#[test]
fn run_failures_are_classified_and_saved() {
    // --- quota ---
    let env = TestEnv::new("run-quota");
    init_git_repo(&env.project);
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "antigravity",
            "--project",
            &project,
            "quota task",
            "--json",
        ],
        &[("FAKE_MODE", "quota")],
    );
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(
        stdout(&out).len() > 2,
        "record is still printed in JSON mode"
    );
    let record = stdout_record(&out);
    assert_eq!(record.status, RunStatus::Failed);
    let step = &record.steps[0];
    assert_eq!(step.status, RunStatus::Failed);
    assert_eq!(step.exit_code, Some(1));
    assert!(step.final_response.is_none());
    let error = step.error.as_deref().unwrap();
    assert!(
        error.contains("exit code 1") || error.contains("code 1"),
        "{error}"
    );
    assert!(error.contains("Too Many Requests"), "{error}");
    let hint = step.hint.as_deref().unwrap();
    assert!(hint.contains("does not bypass"), "{hint}");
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

    // Text summary shows reason and hint.
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "antigravity",
            "--project",
            &project,
            "try again",
        ],
        &[("FAKE_MODE", "quota")],
    );
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let summary = stderr(&out);
    assert!(summary.contains("Run failed"), "{summary}");
    assert!(summary.contains("Reason:"), "{summary}");
    assert!(summary.contains("does not bypass"), "{summary}");

    // --- authentication ---
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "codex",
            "--project",
            &project,
            "unauthenticated task",
            "--json",
        ],
        &[("FAKE_MODE", "auth")],
    );
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let record = stdout_record(&out);
    let step = &record.steps[0];
    assert_eq!(step.failure_kind, Some(vynx_core::FailureKind::Auth));
    let hint = step.hint.as_deref().unwrap();
    assert!(
        hint.contains("not authenticated") || hint.contains("not signed in"),
        "{hint}"
    );
    assert!(hint.contains("codex login"), "{hint}");

    // --- plain error without classification ---
    env.clear_calls();
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "opencode",
            "--project",
            &project,
            "plain failure",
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
        "stdout should contain only the JSON document: {}",
        stdout(&out)
    );

    // --- empty output with exit code 0 ---
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "codex",
            "--project",
            &project,
            "empty response",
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
        step.error.as_deref().unwrap().contains("without output"),
        "{:?}",
        step.error
    );
}

#[test]
fn prompt_text_cannot_inject_agent_flags() {
    let env = TestEnv::new("injection");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    // Antigravity: prompt looks like flags, but remains the value of -p.
    let evil = "--yolo --output-format=text";
    let out = env.run(&[
        "run",
        "--agent",
        "antigravity",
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
            "--output-format".to_string(),
            "json".to_string(),
            "--mode".to_string(),
            "plan".to_string(),
            "-p".to_string(),
            evil.to_string(),
        ]
    );
    assert!(
        !args
            .iter()
            .any(|arg| arg == "--yolo" || arg == "--output-format=text")
    );

    // Codex: prompt is sent via stdin, not arguments.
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

    // OpenCode: prompt is passed after `--`.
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

    // Global config: binaries, model, and extra_args for Codex.
    write_json(
        &env.home.join("config.json"),
        &json!({
            "providers": {
                "codex": {
                    "binary": fake_binary_json(),
                    "model": "global-model",
                    "extra_args": ["--color", "never"]
                },
                "antigravity": { "binary": fake_binary_json() },
                "opencode": { "binary": fake_binary_json() }
            }
        }),
    );
    // Project config: its own model and default_access.
    env.set_project_config(&json!({
        "version": 1,
        "name": "Demo",
        "default_access": "workspace-write",
        "providers": { "codex": { "model": "project-model" } }
    }));

    // Project model overrides global, extra_args are inherited, default_access is applied.
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "codex",
            "--project",
            &project,
            "shared task",
            "--json",
        ],
        &[
            ("FAKE_WRITE_FILE", "merged.txt"),
            ("FAKE_WRITE_CONTENT", "merged\n"),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.project.name, "Demo");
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

    // --model overrides project model too; --access overrides default_access.
    env.clear_calls();
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "task",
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

    // Non-empty project extra_args replaces global.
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
        "task",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.steps[0].model.as_deref(), Some("global-model"));
    let args = call_args(&env.calls()[0]);
    assert!(args.contains(&"--ephemeral".to_string()), "{args:?}");
    assert!(!args.contains(&"--color".to_string()), "{args:?}");
    assert!(args.contains(&"--model".to_string()));
    // Project default_access = read-only, even though no global/project write permissions exist.
    assert_eq!(record.steps[0].access, AccessMode::ReadOnly);

    // doctor respects the global config (codex is available through it).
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
        (json!({ "version": 2 }), "unsupported config version 2"),
        (
            json!({ "version": 1, "unknown_field": true }),
            "unknown field",
        ),
        (json!({ "version": 1, "team": [] }), "`team` is empty"),
        (
            json!({
                "version": 1,
                "team": [{ "role": "custom", "agent": "antigravity" }]
            }),
            "instructions",
        ),
        (
            json!({
                "version": 1,
                "team": [{ "role": "planner", "agent": "antigravity", "access": "superuser" }]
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
            "binary cannot be empty",
        ),
        (
            json!({ "version": 1, "providers": { "codex": { "timeout_secs": 0 } } }),
            "timeout_secs must be greater than 0",
        ),
    ];

    for (config, expected) in cases {
        write_project_config(&env.project, &config);
        let out = env.run(&["team", "run", "--project", &project, "--plan"]);
        assert_eq!(
            out.status.code(),
            Some(1),
            "config {config}:\n{}",
            describe(&out)
        );
        let message = stderr(&out);
        assert!(message.contains("configuration error"), "{message}");
        assert!(message.contains(".vynx"), "{message}");
        assert!(
            message.contains(expected),
            "expected \"{expected}\" in:\n{message}"
        );
    }

    // Broken JSON.
    fs::write(env.project.join(".vynx").join("config.json"), "{ not json").unwrap();
    let out = env.run(&["run", "--agent", "codex", "--project", &project, "task"]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(stderr(&out).contains("invalid JSON"), "{}", stderr(&out));

    // Broken global config also produces a clear error.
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

    // Before approval, an untrusted project config is not used.
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "task",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let message = stderr(&out);
    assert!(message.contains("Project is not trusted"), "{message}");
    assert!(message.contains(".vynx"), "{message}");
    for provider in ["codex", "antigravity", "opencode"] {
        assert!(
            message.contains(&format!("providers.{provider}.binary = ")),
            "{message}"
        );
    }
    assert!(message.contains("vynx trust"), "{message}");
    assert!(stdout(&out).is_empty(), "{}", stdout(&out));
    assert!(env.calls().is_empty(), "agent should not launch");
    assert!(!env.history_dir().exists(), "history should not be created");

    // Status without --grant: untrusted, requested permissions are shown.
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
    assert!(text.contains("Trust status: untrusted"), "{text}");
    assert!(text.contains("--grant"), "{text}");

    // Explicit grant lifts the block.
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
        "task",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.status, RunStatus::Succeeded);
    assert_eq!(env.calls().len(), 1);

    // Changing a sensitive permission in config makes trust stale.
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
        "task",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let message = stderr(&out);
    assert!(
        message.contains("outdated") || message.contains("stale"),
        "{message}"
    );
    assert!(
        message.contains("+ providers.codex.extra_args = [\"--color\" \"never\"]"),
        "{message}"
    );
    assert!(env.calls().is_empty(), "agent should not launch");
    assert_eq!(count_run_dirs(&env), 1, "no new record should be created");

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

    // Re-granting, then changing only the model does not invalidate trust.
    let out = env.run(&["trust", "--project", &project, "--grant"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));

    let mut safe_edit = changed.clone();
    safe_edit["providers"]["codex"]["model"] = json!("gpt-test");
    safe_edit["name"] = json!("New name");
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
        "task",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert_eq!(env.calls().len(), 1);

    // Revoking trust blocks runs again.
    env.clear_calls();
    let out = env.run(&["trust", "--project", &project, "--revoke"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(stdout(&out).contains("revoked"), "{}", stdout(&out));
    let out = env.run(&["run", "--agent", "codex", "--project", &project, "task"]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(
        stderr(&out).contains("Project is not trusted"),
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
    // No sensitive fields: binary comes from global config, access is read-only.
    write_project_config(
        &env.project,
        &json!({
            "version": 1,
            "name": "Safe",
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
        "task",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.status, RunStatus::Succeeded);
    assert_eq!(record.project.name, "Safe");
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

    // read-only run must not allow extra_args to change the sandbox.
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "task",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let message = stderr(&out);
    assert!(message.contains("access mode"), "{message}");
    assert!(message.contains("extra_args"), "{message}");
    assert!(message.contains("--sandbox"), "{message}");
    assert!(stdout(&out).is_empty(), "{}", stdout(&out));
    assert!(env.calls().is_empty(), "agent should not launch");
    assert!(!env.history_dir().exists());

    // doctor also reports the reason instead of "ready".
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
        codex["error"].as_str().unwrap().contains("access mode"),
        "{codex}"
    );

    // A team where builder uses Codex also refuses to start.
    config["providers"]["codex"]["extra_args"] =
        json!(["--dangerously-bypass-approvals-and-sandbox"]);
    env.set_project_config(&config);
    let out = env.run(&["team", "run", "--project", &project, "task"]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let message = stderr(&out);
    assert!(message.contains("team run aborted"), "{message}");
    assert!(message.contains("access mode"), "{message}");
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
    config["providers"]["antigravity"]["extra_args"] = json!(["--vynx-fake-sleep"]);
    config["providers"]["antigravity"]["timeout_secs"] = json!(60);
    env.set_project_config(&config);

    // 1. Limit from provider config (timeout_secs = 1).
    let started = Instant::now();
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "long task",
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
        error.contains("timed out") || error.contains("timeout") || error.contains("time limit"),
        "{error}"
    );
    assert!(error.contains("1s") || error.contains("1 s"), "{error}");
    let hint = step.hint.as_deref().unwrap();
    assert!(hint.contains("--timeout"), "{hint}");
    assert!(hint.contains("providers.codex.timeout_secs"), "{hint}");
    assert!(
        elapsed >= Duration::from_millis(900),
        "timeout fired too early: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(10),
        "timeout fired too late: {elapsed:?}"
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

    // Text summary shows reason and hint.
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "try again",
    ]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let summary = stderr(&out);
    assert!(summary.contains("Run failed"), "{summary}");
    assert!(summary.contains("Reason:"), "{summary}");
    assert!(
        summary.contains("timed out")
            || summary.contains("timeout")
            || summary.contains("time limit"),
        "{summary}"
    );
    assert!(summary.contains("--timeout"), "{summary}");

    // 2. --timeout overrides timeout_secs from config (60s -> 1s).
    let started = Instant::now();
    let out = env.run(&[
        "run",
        "--agent",
        "antigravity",
        "--project",
        &project,
        "long task",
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
    let err_text = record.steps[0].error.as_deref().unwrap();
    assert!(
        err_text.contains("1s") || err_text.contains("1 s"),
        "{err_text:?}"
    );
    assert!(elapsed < Duration::from_secs(10), "{elapsed:?}");

    // 3. In a team, a step timeout stops the chain; remaining steps stay pending.
    let mut config = fake_config(json!({}));
    config["providers"]["codex"]["timeout_secs"] = json!(1);
    env.set_project_config(&config);
    env.clear_calls();
    let started = Instant::now();
    let out = env.run_with_env(
        &["team", "run", "--project", &project, "team task", "--json"],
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
    assert_eq!(providers, ["antigravity", "codex"]);
    assert!(elapsed < Duration::from_secs(15), "{elapsed:?}");

    // 4. Invalid --timeout is rejected by the argument parser.
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "task",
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
        ("codex", "malformed", "invalid JSON"),
        ("codex", "missing", "agent_message"),
        ("antigravity", "malformed", "invalid JSON"),
        ("antigravity", "missing", "response"),
        ("opencode", "malformed", "invalid JSON"),
        ("opencode", "missing", "text"),
        ("antigravity", "plain", "plain text"),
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
                "strict check",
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
        let error = step.error.as_deref().expect("reason should be present");
        assert!(error.contains(needle), "{context}: {error}");
        let hint = step.hint.as_deref().expect("hint should be present");
        assert!(hint.contains("--plain-text"), "{context}: {hint}");
        assert!(
            hint.contains(&format!("providers.{agent}.plain_text = true")),
            "{context}: {hint}"
        );
        assert!(hint.contains("vynx doctor"), "{context}: {hint}");
        assert_eq!(env.calls().len(), 1, "{context}: agent should run once");

        let run_dir = env.history_dir().join(&record.id);
        assert!(
            run_dir
                .join("steps")
                .join("01-task")
                .join("stdout.log")
                .exists(),
            "{context}: step logs should be saved"
        );
    }
}

#[test]
fn plain_text_compatibility_mode_is_explicit() {
    let env = TestEnv::new("plain-text");
    init_git_repo(&env.project);
    let project = env.project_arg();

    // 1. Mode from project config (project must be trusted).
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
            "text",
            "--json",
        ],
        &[("FAKE_MODE", "plain")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.status, RunStatus::Succeeded);
    assert_eq!(
        record.steps[0].final_response.as_deref(),
        Some("plain text from fake agent codex (not JSON)")
    );
    assert_eq!(record.steps[0].failure_kind, None);

    // 2. Antigravity config also supports compatibility mode.
    let mut config = fake_config(json!({}));
    config["providers"]["antigravity"]["plain_text"] = json!(true);
    env.set_project_config(&config);
    env.clear_calls();
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "antigravity",
            "--project",
            &project,
            "text",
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
            .contains("fake agent antigravity")
    );

    // 3. --plain-text flag enables the mode without editing config.
    env.set_project_config(&fake_config(json!({})));
    env.clear_calls();
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "opencode",
            "--project",
            &project,
            "text",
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
            .contains("fake agent opencode")
    );

    // 4. In a team, the flag applies to all steps.
    env.clear_calls();
    let out = env.run_with_env(
        &[
            "team",
            "run",
            "--project",
            &project,
            "shared task",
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
                .contains("plain text"),
            "step {}: {:?}",
            step.index,
            step.final_response
        );
    }
    assert_eq!(env.calls().len(), 3);
}

#[test]
fn plain_text_in_project_config_requires_trust() {
    let env = TestEnv::new("plain-trust");
    // Global config belongs to the user: fake agent binaries are configured
    // there, while project config only requests plain-text compatibility mode.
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
            "task",
            "--json",
        ],
        &[("FAKE_MODE", "plain")],
    );
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let message = stderr(&out);
    assert!(message.contains("Project is not trusted"), "{message}");
    assert!(
        message.contains("providers.codex.plain_text = true"),
        "{message}"
    );
    assert!(message.contains("vynx trust"), "{message}");
    assert!(env.calls().is_empty(), "untrusted config should not launch");

    // After explicit trust grant, the same config works.
    env.trust_project();
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "codex",
            "--project",
            &project,
            "task",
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
            .contains("plain text")
    );
}

#[test]
fn invalid_structured_response_stops_team_chain() {
    let env = TestEnv::new("invalid-chain");
    init_git_repo(&env.project);
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let out = env.run_with_env(
        &["team", "run", "--project", &project, "chain", "--json"],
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
        ["antigravity", "codex"],
        "reviewer should not run after an invalid builder response"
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
        let expected_min = match status["provider"].as_str() {
            Some("antigravity") => "1.1.11",
            Some("claude") => "0.2.0",
            _ => "0.1.0",
        };
        let error = status["error"].as_str().unwrap();
        assert!(
            error.contains(&format!("below the minimum supported {expected_min}")),
            "{error}"
        );
        assert!(error.contains("update"), "{error}");
    }

    env.clear_calls();
    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "codex",
            "--project",
            &project,
            "task",
            "--json",
        ],
        &[("FAKE_VERSION", "fake-agent 0.0.1")],
    );
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let message = stderr(&out);
    assert!(message.contains("below the minimum supported"), "{message}");
    assert!(message.contains("vynx doctor"), "{message}");
    assert!(env.calls().is_empty(), "incompatible CLI should not launch");

    // Unrecognized version does not block, but emits a warning.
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
            warning.contains("could not recognize CLI version"),
            "{warning}"
        );
        let expected_min = match status["provider"].as_str() {
            Some("antigravity") => "1.1.11",
            Some("claude") => "0.2.0",
            _ => "0.1.0",
        };
        assert!(warning.contains(expected_min), "{warning}");
    }
    let out = env.run_with_env(
        &["providers", "--project", &project],
        &[("FAKE_VERSION", "fake-agent dev")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(
        stdout(&out).contains("warning: could not recognize CLI version"),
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

    // --- text ---
    let out = env.run(&["team", "run", "--project", &project, "--plan"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let plan = stdout(&out);
    assert!(plan.contains("Team plan"), "{plan}");
    assert!(plan.contains("planner"), "{plan}");
    assert!(plan.contains("builder"), "{plan}");
    assert!(plan.contains("reviewer"), "{plan}");
    assert!(plan.contains("read-only"), "{plan}");
    assert!(plan.contains("workspace-write"), "{plan}");
    assert!(plan.contains("ready ("), "{plan}");
    assert!(plan.contains("vynx team run"), "{plan}");
    assert!(env.calls().is_empty(), "--plan should not launch agents");
    assert!(
        !env.history_dir().exists(),
        "--plan should not create a history record"
    );

    // --- JSON ---
    let out = env.run(&["team", "run", "--project", &project, "--plan", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let payload = stdout_json(&out);
    assert_eq!(payload["project"]["name"], json!("project"));
    let steps = payload["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 3);
    assert_eq!(steps[0]["role"], json!("planner"));
    assert_eq!(steps[0]["agent"], json!("antigravity"));
    assert_eq!(steps[0]["access"], json!("read-only"));
    assert_eq!(steps[0]["available"], json!(true));
    assert_eq!(steps[1]["role"], json!("builder"));
    assert_eq!(steps[1]["agent"], json!("codex"));
    assert_eq!(steps[1]["access"], json!("workspace-write"));
    assert_eq!(steps[2]["role"], json!("reviewer"));
    assert_eq!(steps[2]["agent"], json!("opencode"));
    assert_eq!(steps[2]["access"], json!("read-only"));
    assert!(steps[0]["version"].as_str().unwrap().contains("fake-agent"));

    // --- some agents unavailable: plan still shows who is missing ---
    let mut config = fake_config(json!({}));
    config["providers"]["opencode"]["binary"] =
        json!(env.root.join("missing-opencode").to_string_lossy());
    env.set_project_config(&config);
    let out = env.run(&["team", "run", "--project", &project, "--plan"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let plan = stdout(&out);
    assert!(plan.contains("unavailable:"), "{plan}");
    assert!(plan.contains("Unavailable: OpenCode"), "{plan}");

    let out = env.run(&["team", "run", "--project", &project, "--plan", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let payload = stdout_json(&out);
    let steps = payload["steps"].as_array().unwrap();
    assert_eq!(steps[2]["available"], json!(false));
    assert!(steps[2]["error"].as_str().unwrap().contains("not found"));
}

#[test]
fn team_run_executes_chain_and_passes_previous_outputs() {
    let env = TestEnv::new("team-run");
    init_git_repo(&env.project);
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();
    let task = "Add retries to the HTTP client";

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
        (
            1usize,
            "planner",
            ProviderId::Antigravity,
            AccessMode::ReadOnly,
        ),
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
            "step {role}: {:?}",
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
            "step prompt should contain the user task"
        );
        assert!(step.final_response.as_deref().unwrap().contains("FAKE"));
    }
    assert!(
        record.steps[0]
            .final_response
            .as_deref()
            .unwrap()
            .contains("FAKE antigravity response")
    );
    assert!(
        record.steps[1]
            .final_response
            .as_deref()
            .unwrap()
            .contains("FAKE codex response")
    );
    assert!(
        record.steps[2]
            .final_response
            .as_deref()
            .unwrap()
            .contains("FAKE opencode response")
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

    // Working tree changes: file created only by the builder step.
    let changes = record
        .changes
        .as_ref()
        .expect("git repository should be tracked");
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0].path, "src/retry.rs");
    assert_eq!(changes[0].status, "??");
    assert!(!changes[0].preexisting);
    assert_eq!(
        fs::read_to_string(env.project.join("src").join("retry.rs")).unwrap(),
        "pub fn retry() {}\n"
    );

    // --- exact prompts received by each agent ---
    let calls = env.calls();
    assert_eq!(calls.len(), 3);
    let providers: Vec<String> = calls.iter().map(call_provider).collect();
    assert_eq!(providers, ["antigravity", "codex", "opencode"]);
    for call in &calls {
        assert_same_dir(&call_cwd(call), &env.project);
    }

    // Step 1: planner receives role instructions and user task, without previous steps.
    let plan_args = call_args(&calls[0]);
    assert!(plan_args.windows(2).any(|p| p == ["--mode", "plan"]));
    assert!(
        plan_args
            .windows(2)
            .any(|p| p == ["--output-format", "json"])
    );
    let planner_prompt = call_prompt(&calls[0]);
    assert!(
        planner_prompt.contains("You are Planner"),
        "{planner_prompt}"
    );
    assert!(planner_prompt.contains("## User Task"), "{planner_prompt}");
    assert!(planner_prompt.contains(task), "{planner_prompt}");
    assert!(
        !planner_prompt.contains("Previous Step Outputs"),
        "{planner_prompt}"
    );

    // Step 2: builder receives the task and the planner's output.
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
    assert!(
        builder_prompt.contains("You are Builder"),
        "{builder_prompt}"
    );
    assert!(builder_prompt.contains(task), "{builder_prompt}");
    assert!(
        builder_prompt.contains("### Step 1 · planner · Antigravity"),
        "{builder_prompt}"
    );
    assert!(
        builder_prompt.contains("FAKE antigravity response"),
        "{builder_prompt}"
    );
    assert!(
        !builder_prompt.contains("FAKE codex response"),
        "should not contain its own previous responses"
    );
    assert_eq!(
        record.steps[1].prompt, builder_prompt,
        "saved step prompt should match the sent prompt"
    );

    // Step 3: reviewer receives both previous outputs and runs in read-only mode.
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
    assert!(
        review_prompt.contains("You are Reviewer"),
        "{review_prompt}"
    );
    assert!(review_prompt.contains(task), "{review_prompt}");
    assert!(
        review_prompt.contains("### Step 1 · planner · Antigravity"),
        "{review_prompt}"
    );
    assert!(
        review_prompt.contains("FAKE antigravity response"),
        "{review_prompt}"
    );
    assert!(
        review_prompt.contains("### Step 2 · builder · Codex"),
        "{review_prompt}"
    );
    assert!(
        review_prompt.contains("FAKE codex response"),
        "{review_prompt}"
    );
    assert_eq!(record.steps[2].prompt, review_prompt);

    // --- step logs ---
    let run_dir = env.history_dir().join(&record.id);
    for (dir, marker) in [
        ("steps/01-planner", "FAKE antigravity response"),
        ("steps/02-builder", "FAKE codex response"),
        ("steps/03-reviewer", "FAKE opencode response"),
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

    // --- text output: per-step report on stdout, summary on stderr ---
    env.clear_calls();
    let out = env.run(&["team", "run", "--project", &project, "Short task"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let report = stdout(&out);
    assert!(report.contains("## 1. planner · Antigravity"), "{report}");
    assert!(report.contains("## 2. builder · Codex"), "{report}");
    assert!(report.contains("## 3. reviewer · OpenCode"), "{report}");
    assert!(report.contains("FAKE antigravity response"), "{report}");
    assert!(report.contains("FAKE opencode response"), "{report}");
    let summary = stderr(&out);
    assert!(summary.contains("Team · project \"project\""), "{summary}");
    assert!(summary.contains("Task: Short task"), "{summary}");
    assert!(summary.contains("Team result: succeeded in"), "{summary}");
    assert!(
        summary.contains("planner · antigravity · read-only · succeeded"),
        "{summary}"
    );
    assert!(
        summary.contains("builder · codex · workspace-write · succeeded"),
        "{summary}"
    );
    assert!(
        summary.contains("reviewer · opencode · read-only · succeeded"),
        "{summary}"
    );
    assert!(summary.contains("Logs and run record:"), "{summary}");

    // --- --quiet: report only, without progress output ---
    let out = env.run(&[
        "team",
        "run",
        "--project",
        &project,
        "Quiet task",
        "--quiet",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(stdout(&out).contains("## 1. planner"), "{}", stdout(&out));
    assert!(!stderr(&out).contains("[antigravity]"), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("Team result: succeeded"),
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
            { "role": "planner", "agent": "antigravity" },
            { "role": "builder", "agent": "codex", "access": "read-only" },
            {
                "role": "custom",
                "name": "security",
                "agent": "opencode",
                "instructions": "Check changes for leaked secrets."
            },
            { "role": "fixer", "agent": "codex" },
            { "role": "reviewer", "agent": "antigravity", "instructions": "Final check: keep it brief." }
        ]
    })));
    let project = env.project_arg();

    // Plan: default access per role and explicit builder -> read-only override.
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
    assert_eq!(
        agents,
        ["antigravity", "codex", "opencode", "codex", "antigravity"]
    );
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

    // Run: builder in read-only, fixer (workspace-write) modifies a file.
    let out = env.run_with_env(
        &[
            "team",
            "run",
            "--project",
            &project,
            "check access modes",
            "--json",
        ],
        &[
            ("FAKE_WRITE_FILE", "fixer.txt"),
            ("FAKE_WRITE_CONTENT", "fixed\n"),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.status, RunStatus::Succeeded);
    let calls = env.calls();
    let providers: Vec<String> = calls.iter().map(call_provider).collect();
    assert_eq!(
        providers,
        ["antigravity", "codex", "opencode", "codex", "antigravity"]
    );

    // Custom role receives its own instructions and name.
    let security_prompt = call_prompt(&calls[2]);
    assert!(
        security_prompt.starts_with("Check changes for leaked secrets."),
        "{security_prompt}"
    );
    assert!(
        security_prompt.contains("### Step 2 · builder · Codex"),
        "{security_prompt}"
    );
    assert!(
        security_prompt.contains("FAKE codex response"),
        "{security_prompt}"
    );
    assert_eq!(record.steps[2].role, "security");
    assert_eq!(
        record.steps[2].log_dir.as_deref(),
        Some("steps/03-security")
    );

    // Fixer receives outputs of the three previous steps and modifies the file.
    let fixer_prompt = call_stdin(&calls[3]);
    assert!(fixer_prompt.contains("You are Fixer"), "{fixer_prompt}");
    assert!(
        fixer_prompt.contains("### Step 3 · security · OpenCode"),
        "{fixer_prompt}"
    );
    assert!(
        fixer_prompt.contains("Check changes for leaked secrets."),
        "{fixer_prompt}"
    );
    assert!(
        fixer_prompt.contains("FAKE opencode response"),
        "{fixer_prompt}"
    );
    assert_eq!(calls[3]["args"][4], json!("workspace-write"));
    assert_eq!(record.steps[3].access, AccessMode::WorkspaceWrite);

    // Reviewer: custom instructions instead of the built-in prompt.
    let reviewer_prompt = call_prompt(&calls[4]);
    assert!(
        reviewer_prompt.starts_with("Final check: keep it brief."),
        "{reviewer_prompt}"
    );
    assert!(
        !reviewer_prompt.contains("You are Reviewer"),
        "{reviewer_prompt}"
    );
    assert!(
        reviewer_prompt.contains("### Step 4 · fixer · Codex"),
        "{reviewer_prompt}"
    );

    // Only the file created by fixer appears in changes: read-only steps wrote nothing.
    let changes = record.changes.as_ref().unwrap();
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0].path, "fixer.txt");
    assert_eq!(
        fs::read_to_string(env.project.join("fixer.txt")).unwrap(),
        "fixed\n"
    );
}

#[test]
fn team_stops_on_failed_step_and_marks_rest_pending() {
    let env = TestEnv::new("team-fail");
    init_git_repo(&env.project);
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    // --- quota error on builder step: reviewer does not launch ---
    let out = env.run_with_env(
        &[
            "team",
            "run",
            "--project",
            &project,
            "build a feature",
            "--json",
        ],
        &[("FAKE_FAIL_PROVIDER", "codex"), ("FAKE_FAIL_MODE", "quota")],
    );
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.status, RunStatus::Failed);
    assert!(
        record
            .error
            .as_deref()
            .unwrap()
            .contains("step 2 (builder)"),
        "{:?}",
        record.error
    );

    assert_eq!(record.steps[0].status, RunStatus::Succeeded);
    assert!(
        record.steps[0]
            .final_response
            .as_deref()
            .unwrap()
            .contains("FAKE antigravity response")
    );

    let failed = &record.steps[1];
    assert_eq!(failed.status, RunStatus::Failed);
    assert_eq!(failed.exit_code, Some(1));
    assert_eq!(failed.failure_kind, Some(vynx_core::FailureKind::Quota));
    assert!(
        failed.hint.as_deref().unwrap().contains("does not bypass"),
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
        "prompt should not be built for a step that never started"
    );
    assert_eq!(pending.log_dir.as_deref(), Some("steps/03-reviewer"));

    let calls = env.calls();
    let providers: Vec<String> = calls.iter().map(call_provider).collect();
    assert_eq!(
        providers,
        ["antigravity", "codex"],
        "subsequent steps should not launch after a failure"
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

    // --- text failure summary ---
    let out = env.run_with_env(
        &["team", "run", "--project", &project, "try again"],
        &[
            ("FAKE_FAIL_PROVIDER", "antigravity"),
            ("FAKE_FAIL_MODE", "auth"),
        ],
    );
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let summary = stderr(&out);
    assert!(summary.contains("Team result: failed after"), "{summary}");
    assert!(summary.contains("Reason: step 1 (planner)"), "{summary}");
    assert!(summary.contains("Hint:"), "{summary}");
    assert!(summary.contains("agy login"), "{summary}");
    assert!(
        summary.contains("pending") || summary.contains("not started"),
        "{summary}"
    );

    // --- unclassified failure on the first step ---
    let out = env.run_with_env(
        &["team", "run", "--project", &project, "third run", "--json"],
        &[
            ("FAKE_FAIL_PROVIDER", "antigravity"),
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
        json!(env.root.join("missing-opencode").to_string_lossy());
    env.set_project_config(&config);
    let project = env.project_arg();

    let out = env.run(&["team", "run", "--project", &project, "task", "--json"]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let message = stderr(&out);
    assert!(message.contains("team run aborted"), "{message}");
    assert!(message.contains("OpenCode"), "{message}");
    assert!(message.contains("vynx doctor"), "{message}");
    assert!(stdout(&out).is_empty(), "stdout: {}", stdout(&out));
    assert!(env.calls().is_empty(), "no agent should launch");
    assert!(
        !env.history_dir().exists(),
        "no history record should be created"
    );

    // Even available early agents must not launch before preflight checks all of them.
    let mut config = fake_config(json!({}));
    config["providers"]["antigravity"]["binary"] =
        json!(env.root.join("missing-antigravity").to_string_lossy());
    env.set_project_config(&config);
    let out = env.run(&["team", "run", "--project", &project, "task"]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(stderr(&out).contains("Antigravity"), "{}", stderr(&out));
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

    // Empty history.
    let out = env.run(&["history"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(
        stdout(&out).contains("Run history is empty"),
        "{}",
        stdout(&out)
    );
    let out = env.run(&["history", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert_eq!(stdout_json(&out), json!([]));

    // Single run and team run.
    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "single task",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let single = stdout_record(&out);
    let out = env.run(&["team", "run", "--project", &project, "--json", "team task"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let team = stdout_record(&out);
    assert_ne!(single.id, team.id);

    // JSON list: both records, each deserializable as RunRecord.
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

    // Limit.
    let out = env.run(&["history", "--json", "--limit", "1"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert_eq!(stdout_json(&out).as_array().unwrap().len(), 1);

    // Filter by project: this project vs another.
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
        stdout(&out).contains("No runs matched the filter"),
        "{}",
        stdout(&out)
    );

    // Text list.
    let out = env.run(&["history"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let body = stdout(&out);
    assert!(body.contains("Run history"), "{body}");
    assert!(body.contains(&single.id), "{body}");
    assert!(body.contains(&team.id), "{body}");
    assert!(body.contains("single"), "{body}");
    assert!(body.contains("team"), "{body}");
    assert!(body.contains("vynx history show"), "{body}");

    // show: text.
    let out = env.run(&["history", "show", &single.id]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let shown = stdout(&out);
    assert!(shown.contains(&format!("Run {}", single.id)), "{shown}");
    assert!(shown.contains("Task:"), "{shown}");
    assert!(shown.contains("single task"), "{shown}");
    assert!(shown.contains("Steps:"), "{shown}");
    assert!(
        shown.contains("1. task · codex · read-only · succeeded"),
        "{shown}"
    );
    assert!(shown.contains("Responses:"), "{shown}");
    assert!(shown.contains("FAKE codex response"), "{shown}");
    assert!(shown.contains("Git working tree"), "{shown}");

    // show: JSON matches the run record.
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

    // show --final: only the last final response (for pipelines).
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

    // show: team run in text mode shows all steps and responses.
    let out = env.run(&["history", "show", &team.id]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let shown = stdout(&out);
    assert!(
        shown.contains("1. planner · antigravity · read-only · succeeded"),
        "{shown}"
    );
    assert!(
        shown.contains("3. reviewer · opencode · read-only · succeeded"),
        "{shown}"
    );
    assert!(
        shown.contains("### Step 1 · planner · Antigravity"),
        "{shown}"
    );
    assert!(
        shown.contains("### Step 3 · reviewer · OpenCode"),
        "{shown}"
    );
    assert!(shown.contains("FAKE antigravity response"), "{shown}");
    assert!(shown.contains("FAKE opencode response"), "{shown}");

    // Errors: non-existent and invalid run ID.
    let out = env.run(&["history", "show", "20990101-000000-abcdef"]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(stderr(&out).contains("run not found"), "{}", stderr(&out));

    let out = env.run(&["history", "show", "../evil", "--json"]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(stderr(&out).contains("invalid run ID"), "{}", stderr(&out));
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
            "will fail",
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
    assert!(shown.contains("status: failed"), "{shown}");
    assert!(shown.contains("Reason:"), "{shown}");
    assert!(
        shown.contains("1. task · codex · read-only · failed"),
        "{shown}"
    );
    assert!(shown.contains("hint:"), "{shown}");
    assert!(shown.contains("No responses"), "{shown}");

    // Failed run is also available via --json and preserves classification.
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

    // --final for a run without a response prints nothing and exits 0.
    let out = env.run(&["history", "show", &record.id, "--final"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert_eq!(stdout(&out).trim(), "");
}

// ---------------------------------------------------------------------------
// Cancellation via agent runner API
// ---------------------------------------------------------------------------

#[test]
fn cancel_stops_running_agent_process() {
    let env = TestEnv::new("cancel");
    let log_dir = env.root.join("cancel-logs");
    let config = vynx_core::config::ProviderConfig {
        binary: Some(fake_agent_bin().to_string_lossy().into_owned()),
        model: None,
        // Only the fake agent understands this flag: it sleeps for 30 seconds.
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
                prompt: "long task".to_string(),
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
        // Agent is still alive: without cancellation it would sleep for 30 seconds.
        assert!(
            !task.is_finished(),
            "agent should not have finished on its own"
        );
        cancel_tx.send(true).unwrap();

        let outcome = task.await.unwrap();
        (outcome, started.elapsed())
    });

    assert_eq!(outcome.status, RunStatus::Cancelled, "{:?}", outcome.error);
    assert!(
        elapsed < Duration::from_secs(10),
        "cancellation took too long: {elapsed:?}"
    );
    assert!(outcome.final_response.is_none());
    assert!(outcome.error.is_none());
    assert!(
        log_dir.join("stdout.log").exists() && log_dir.join("stderr.log").exists(),
        "step logs should be written even when cancelled"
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
                prompt: "long task".to_string(),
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

        // Wait until the agent has actually spawned the background grandchild.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !started.exists() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            started.exists(),
            "agent did not spawn background grandchild"
        );
        assert!(
            !task.is_finished(),
            "agent should not have finished on its own"
        );
        assert!(
            !marker.exists(),
            "grandchild should not have written marker yet"
        );

        cancel_tx.send(true).unwrap();
        let outcome = task.await.unwrap();
        // Wait longer than the grandchild's delay: if it survived, the marker will appear.
        tokio::time::sleep(Duration::from_millis(1900)).await;
        outcome
    });

    assert_eq!(outcome.status, RunStatus::Cancelled, "{:?}", outcome.error);
    assert!(
        !marker.exists(),
        "background grandchild should be terminated along with the agent"
    );
}

#[test]
fn finished_step_kills_lingering_process_tree() {
    let env = TestEnv::new("tree-leftover");
    init_git_repo(&env.project);
    let marker = env.root.join("lingering.txt");
    let started = env.root.join("lingering.txt.started");
    let mut config = fake_config(json!({}));
    config["providers"]["antigravity"]["extra_args"] = json!([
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
        "antigravity",
        "--project",
        &project,
        "task",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(
        started.exists(),
        "agent should have spawned the background grandchild"
    );
    assert!(
        !marker.exists(),
        "grandchild should not have written marker yet"
    );

    std::thread::sleep(Duration::from_millis(1900));
    assert!(
        !marker.exists(),
        "background grandchild should not outlive the finished step"
    );
}

// ---------------------------------------------------------------------------
// 0.3.3: isolated worktrees, parallel steps, and result merging
// ---------------------------------------------------------------------------

fn git_output(project: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(project)
        .args(args)
        .output()
        .expect("git is unavailable");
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
            { "role": "reviewer", "agent": "antigravity", "access": "workspace-write" },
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
            "build feature",
        ],
        &[
            ("FAKE_WRITE_FILE", "feature.txt"),
            ("FAKE_WRITE_CONTENT", "from isolated worktree\n"),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let rec = stdout_record(&out);
    assert_eq!(rec.status, RunStatus::Succeeded);
    assert!(rec.isolated, "run should be marked as isolated");
    assert!(!rec.parallel);
    assert!(rec.base_commit.is_some(), "base commit should be recorded");
    let step = &rec.steps[0];
    assert!(
        step.worktree_path.is_some(),
        "worktree path should be saved"
    );
    assert!(
        step.worktree_branch.is_some(),
        "step branch should be saved"
    );
    assert!(step.commit.is_some(), "changes should be committed");
    let merge = rec.merge.as_ref().expect("merge report is required");
    assert_eq!(merge.status, vynx_core::MergeStatus::Merged);
    assert_eq!(merge.steps.len(), 1);
    assert_eq!(merge.steps[0].status, vynx_core::MergeStatus::Merged);
    assert_eq!(
        fs::read_to_string(env.project.join("feature.txt")).unwrap(),
        "from isolated worktree\n"
    );
    assert!(git_is_clean(&env.project), "project should remain clean");
    assert!(
        vynx_branches(&env.project).is_empty(),
        "temporary branches should be removed after merge"
    );
    assert_eq!(
        fs::read_dir(env.home.join("worktrees"))
            .map(|d| d.flatten().count())
            .unwrap_or(0),
        0,
        "temporary worktrees should be removed"
    );

    let show = env.run(&["history", "show", &rec.id, "--diff"]);
    assert_eq!(show.status.code(), Some(0), "{}", describe(&show));
    let shown = stdout(&show);
    assert!(shown.contains("branch "), "{shown}");
    assert!(shown.contains("feature.txt"), "{shown}");
    assert!(shown.contains("Merge"), "{shown}");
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
                "task",
            ],
            &[
                ("FAKE_WRITE_FILE", "draft.txt"),
                ("FAKE_WRITE_CONTENT", "draft\n"),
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
            "changes should not land in project with strategy {strategy}"
        );
        assert!(git_is_clean(&env.project));
        assert_eq!(
            vynx_branches(&env.project).len() == 1,
            keep_branch,
            "branch should be {} with strategy {strategy}",
            if keep_branch { "kept" } else { "deleted" }
        );
    }
}

#[test]
fn isolated_run_refuses_dirty_tree_and_missing_git_without_history() {
    // Dirty working tree.
    let dirty = TestEnv::new("wt-dirty");
    init_git_repo(&dirty.project);
    dirty.set_project_config(&fake_config(json!({})));
    fs::write(dirty.project.join("main.txt"), "dirty change\n").unwrap();
    let out = dirty.run(&[
        "run",
        "--project",
        &dirty.project_arg(),
        "--agent",
        "codex",
        "--isolated",
        "task",
    ]);
    assert_ne!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(
        stderr(&out).contains("uncommitted changes"),
        "should explain uncommitted changes:\n{}",
        describe(&out)
    );
    assert_eq!(count_run_dirs(&dirty), 0, "history should not be created");

    // Directory is not a git repository at all.
    let no_git = TestEnv::new("wt-nogit");
    no_git.set_project_config(&fake_config(json!({})));
    let out = no_git.run(&[
        "run",
        "--project",
        &no_git.project_arg(),
        "--agent",
        "codex",
        "--isolated",
        "task",
    ]);
    assert_ne!(out.status.code(), Some(0), "{}", describe(&out));
    assert!(
        stderr(&out).contains("git"),
        "should explain missing git:\n{}",
        describe(&out)
    );
    assert_eq!(count_run_dirs(&no_git), 0, "history should not be created");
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
            "independent tasks",
        ],
        &[
            ("FAKE_WRITE_FILE_CODEX", "codex.txt"),
            ("FAKE_WRITE_CONTENT_CODEX", "from codex\n"),
            ("FAKE_WRITE_FILE_ANTIGRAVITY", "antigravity.txt"),
            ("FAKE_WRITE_CONTENT_ANTIGRAVITY", "from antigravity\n"),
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

    // Each step ran in its own worktree, distinct from the project directory.
    let cwds: Vec<PathBuf> = env.calls().iter().map(call_cwd).collect();
    assert_eq!(cwds.len(), 2, "each agent should be called once");
    assert_ne!(cwds[0], cwds[1], "step worktrees should be distinct");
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
        "agents should run in the recorded worktrees"
    );
    for cwd in &actual {
        assert_ne!(
            cwd, &project_canon,
            "agent should not run directly in the project directory"
        );
        assert!(
            cwd.starts_with(env.home.join("worktrees")),
            "worktree should be under VYNX_HOME/worktrees: {}",
            cwd.display()
        );
    }

    assert_eq!(
        fs::read_to_string(env.project.join("codex.txt")).unwrap(),
        "from codex\n"
    );
    assert_eq!(
        fs::read_to_string(env.project.join("antigravity.txt")).unwrap(),
        "from antigravity\n"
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
            "shared file",
        ],
        &[
            ("FAKE_WRITE_FILE_CODEX", "shared.txt"),
            ("FAKE_WRITE_CONTENT_CODEX", "codex version\n"),
            ("FAKE_WRITE_FILE_ANTIGRAVITY", "shared.txt"),
            ("FAKE_WRITE_CONTENT_ANTIGRAVITY", "antigravity version\n"),
        ],
    );
    assert_ne!(out.status.code(), Some(0), "{}", describe(&out));
    let rec = stdout_record(&out);
    assert_eq!(rec.status, RunStatus::Failed);
    let merge = rec.merge.as_ref().expect("merge report is required");
    assert_eq!(merge.status, vynx_core::MergeStatus::Conflict);
    assert!(
        merge.conflicts.iter().any(|c| c == "shared.txt"),
        "conflicting file should be listed in report: {:?}",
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
    // The first step merged cleanly; the second conflicted and was aborted:
    // the project stays at the first step's version with no unfinished merge.
    assert_eq!(
        fs::read_to_string(env.project.join("shared.txt")).unwrap(),
        "codex version\n"
    );
    assert!(
        git_is_clean(&env.project),
        "project should be restored to a clean state"
    );
    let branches = vynx_branches(&env.project);
    assert_eq!(
        branches.len(),
        1,
        "conflicting branch should be preserved: {branches:?}"
    );

    let show = env.run(&["history", "show", &rec.id, "--diff"]);
    assert_eq!(show.status.code(), Some(0), "{}", describe(&show));
    let shown = stdout(&show);
    assert!(shown.contains("conflict"), "{shown}");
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
            "two steps",
        ],
        &[
            ("FAKE_WRITE_FILE_CODEX", "ok.txt"),
            ("FAKE_WRITE_CONTENT_CODEX", "succeeded\n"),
            ("FAKE_FAIL_PROVIDER", "antigravity"),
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
        "succeeded\n"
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
            "long parallel task".into(),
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
        assert!(!task.is_finished(), "steps should still be running");
        cancel_tx.send(true).unwrap();
        let record = task.await.unwrap();
        (record, started.elapsed())
    });
    assert!(
        elapsed < Duration::from_secs(12),
        "cancellation took too long: {elapsed:?}"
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
    // The engine is invoked directly (not via CLI), so we set agent env vars
    // in the test process. CLI tests explicitly clear them in base_command.
    unsafe { std::env::set_var("FAKE_WRITE_FILE_ANTIGRAVITY", "antigravity.txt") };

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
            "cancel a single step".into(),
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
        assert!(!task.is_finished(), "steps should still be running");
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
    assert!(env.project.join("antigravity.txt").exists());
    assert!(git_is_clean(&env.project));
    assert!(vynx_branches(&env.project).is_empty());
    unsafe { std::env::remove_var("FAKE_WRITE_FILE_ANTIGRAVITY") };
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
    fs::write(orphan.join("stale.txt"), "orphaned worktree\n").unwrap();

    let out = env.run(&["worktrees", "prune", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let value = stdout_json(&out);
    let removed = value["removed"].as_array().unwrap();
    assert!(
        removed
            .iter()
            .any(|p| p.as_str().unwrap().contains("orphan-run-000001")),
        "orphaned worktree should be removed: {value}"
    );
    assert!(!orphan.exists());
}

#[test]
fn legacy_gemini_and_agy_aliases_work_in_cli_and_config() {
    let env = TestEnv::new("legacy-aliases");
    let fake = fake_binary_json();
    // Legacy project config using "gemini" key in both providers and team.
    env.set_project_config(&json!({
        "version": 1,
        "default_access": "read-only",
        "providers": {
            "gemini": { "binary": fake }
        },
        "team": [
            { "role": "planner", "agent": "gemini" }
        ]
    }));
    let project = env.project_arg();

    // --agent gemini and --agent agy both resolve to ProviderId::Antigravity.
    for alias in ["gemini", "agy"] {
        let out = env.run(&[
            "run",
            "--agent",
            alias,
            "--project",
            &project,
            "--json",
            "alias check",
        ]);
        assert_eq!(
            out.status.code(),
            Some(0),
            "alias={alias}: {}",
            describe(&out)
        );
        let record = stdout_record(&out);
        assert_eq!(record.steps[0].agent, ProviderId::Antigravity);
        assert!(
            record.steps[0]
                .final_response
                .as_deref()
                .unwrap()
                .contains("FAKE antigravity response")
        );
    }
}

#[test]
fn quota_command_reports_json_and_text_errors_when_clis_missing() {
    let env = TestEnv::new("quota-missing");
    let missing = env.root.join("no-such-cli").to_string_lossy().into_owned();
    env.set_project_config(&json!({
        "version": 1,
        "providers": {
            "codex": { "binary": missing },
            "antigravity": { "binary": missing }
        }
    }));
    let project = env.project_arg();

    let out = env.run(&["quota", "--project", &project, "--json"]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let items = stdout_json(&out);
    let arr = items.as_array().unwrap();
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["provider"], json!("codex"));
    assert_eq!(arr[0]["available"], json!(false));
    assert!(arr[0]["error"].as_str().is_some());
    assert_eq!(arr[1]["provider"], json!("antigravity"));
    assert_eq!(arr[1]["available"], json!(false));
    assert!(arr[1]["error"].as_str().is_some());

    let out = env.run(&["quota", "--project", &project]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    let body = stdout(&out);
    assert!(body.contains("VYNX quota"), "{body}");
    assert!(body.contains("[--] Codex"), "{body}");
    assert!(body.contains("[--] Antigravity"), "{body}");
}

#[test]
fn config_show_and_path_report_effective_merged_settings() {
    let env = TestEnv::new("config-show");
    fs::write(
        env.home.join("config.json"),
        serde_json::to_string_pretty(&json!({
            "providers": {
                "codex": {
                    "binary": "/global/codex",
                    "model": "global-codex-model",
                    "extra_args": ["--global-flag"]
                }
            }
        }))
        .unwrap(),
    )
    .unwrap();
    env.set_project_config(&json!({
        "version": 1,
        "name": "demo-app",
        "default_access": "workspace-write",
        "providers": {
            "codex": {
                "model": "project-codex-model"
            }
        }
    }));
    let project = env.project_arg();

    let out = env.run(&["config", "path", "--project", &project, "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let paths = stdout_json(&out);
    assert_eq!(paths["global"]["exists"], json!(true));
    assert_eq!(paths["project"]["exists"], json!(true));

    let out = env.run(&["config", "show", "--project", &project, "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let shown = stdout_json(&out);
    assert_eq!(shown["project"]["name"], json!("demo-app"));
    assert_eq!(shown["default_access"], json!("workspace-write"));
    // Field-by-field merge: binary and extra_args from global, model overridden by project.
    assert_eq!(
        shown["providers"]["codex"]["binary"],
        json!("/global/codex")
    );
    assert_eq!(
        shown["providers"]["codex"]["model"],
        json!("project-codex-model")
    );
    assert_eq!(
        shown["providers"]["codex"]["extra_args"],
        json!(["--global-flag"])
    );
    assert_eq!(shown["team"].as_array().unwrap().len(), 3);

    let out = env.run(&["config", "show", "--project", &project]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let body = stdout(&out);
    assert!(body.contains("VYNX effective configuration"), "{body}");
    assert!(body.contains("demo-app"), "{body}");
    assert!(body.contains("project-codex-model"), "{body}");
    assert!(body.contains("/global/codex"), "{body}");
}

#[test]
fn history_delete_removes_record_and_rejects_missing_or_invalid_id() {
    let env = TestEnv::new("history-delete");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "--json",
        "temporary run",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);

    let out = env.run(&["history", "delete", &record.id, "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    assert_eq!(stdout_json(&out)["deleted"], json!(record.id));

    // Record is gone: deleting or showing again fails with RunNotFound.
    let out = env.run(&["history", "show", &record.id]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(stderr(&out).contains("run not found"), "{}", stderr(&out));

    let out = env.run(&["history", "delete", "../escape"]);
    assert_eq!(out.status.code(), Some(1), "{}", describe(&out));
    assert!(stderr(&out).contains("invalid run ID"), "{}", stderr(&out));
}

#[test]
fn history_filter_by_status_search_and_export_markdown() {
    let env = TestEnv::new("history-filter-export");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let ok_out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "--json",
        "Refactor alpha parser",
    ]);
    assert_eq!(ok_out.status.code(), Some(0), "{}", describe(&ok_out));
    let ok_rec = stdout_record(&ok_out);

    let fail_out = env.run_with_env(
        &[
            "run",
            "--agent",
            "codex",
            "--project",
            &project,
            "--json",
            "Fix beta crash",
        ],
        &[("FAKE_MODE", "exit1")],
    );
    assert_eq!(fail_out.status.code(), Some(1), "{}", describe(&fail_out));
    let fail_rec = stdout_record(&fail_out);

    // Filter by --status failed.
    let out = env.run(&["history", "--status", "failed", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let arr = stdout_json(&out);
    assert_eq!(arr.as_array().unwrap().len(), 1);
    assert_eq!(arr[0]["id"], json!(fail_rec.id));

    // Filter by case-insensitive --search.
    let out = env.run(&["history", "--search", "ALPHA", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let arr = stdout_json(&out);
    assert_eq!(arr.as_array().unwrap().len(), 1);
    assert_eq!(arr[0]["id"], json!(ok_rec.id));

    // Export to stdout and to a Markdown file.
    let out = env.run(&["history", "export", &ok_rec.id]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let md = stdout(&out);
    assert!(md.contains(&format!("# VYNX Run `{}`", ok_rec.id)), "{md}");
    assert!(md.contains("Refactor alpha parser"), "{md}");
    assert!(md.contains("FAKE codex response"), "{md}");

    let export_path = env.root.join("reports").join("run.md");
    let out = env.run(&[
        "history",
        "export",
        &ok_rec.id,
        "--output",
        &export_path.to_string_lossy(),
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let saved = fs::read_to_string(&export_path).unwrap();
    assert_eq!(saved, md);
}

#[test]
fn history_prune_keeps_newest_and_deletes_older() {
    let env = TestEnv::new("history-prune");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let mut ids = Vec::new();
    for label in ["first", "second", "third"] {
        let out = env.run(&[
            "run",
            "--agent",
            "codex",
            "--project",
            &project,
            "--json",
            label,
        ]);
        assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
        ids.push(stdout_record(&out).id);
        std::thread::sleep(Duration::from_millis(15));
    }

    let out = env.run(&["history", "prune", "--keep", "1", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let payload = stdout_json(&out);
    assert_eq!(payload["kept"], json!(1));
    assert_eq!(payload["deleted"].as_array().unwrap().len(), 2);

    let list_out = env.run(&["history", "--json"]);
    assert_eq!(list_out.status.code(), Some(0), "{}", describe(&list_out));
    let remaining = stdout_json(&list_out);
    assert_eq!(remaining.as_array().unwrap().len(), 1);
    assert_eq!(remaining[0]["id"], json!(ids[2]));
}

#[test]
fn run_continue_includes_previous_run_context() {
    let env = TestEnv::new("run-continue");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let first_out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "--json",
        "Inspect architecture",
    ]);
    assert_eq!(first_out.status.code(), Some(0), "{}", describe(&first_out));
    let first = stdout_record(&first_out);

    let second_out = env.run(&[
        "run",
        "--agent",
        "codex",
        "--project",
        &project,
        "--continue",
        &first.id,
        "--json",
        "Now write unit tests",
    ]);
    assert_eq!(
        second_out.status.code(),
        Some(0),
        "{}",
        describe(&second_out)
    );
    let second = stdout_record(&second_out);
    assert!(
        second.task.contains("## Conversation History"),
        "{}",
        second.task
    );
    assert!(
        second.task.contains("Inspect architecture"),
        "{}",
        second.task
    );
    assert!(
        second.task.contains("FAKE codex response"),
        "{}",
        second.task
    );
    assert!(
        second
            .task
            .ends_with("## Current Task\n\nNow write unit tests"),
        "{}",
        second.task
    );
}

#[test]
fn run_single_claude_works_end_to_end() {
    let env = TestEnv::new("run-claude");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let out = env.run(&[
        "run",
        "--agent",
        "claude",
        "--project",
        &project,
        "--json",
        "Audit error handling",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.steps[0].agent, ProviderId::Claude);
    assert!(
        record.steps[0]
            .final_response
            .as_deref()
            .unwrap()
            .contains("FAKE claude response")
    );
    let usage = record.steps[0].usage.as_ref().unwrap();
    assert_eq!(usage.input_tokens, Some(40));
    assert_eq!(usage.output_tokens, Some(15));
    assert_eq!(usage.cost_usd, Some(0.002));
}

#[test]
fn run_single_workbuddy_works_end_to_end() {
    let env = TestEnv::new("run-workbuddy");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "workbuddy",
            "--project",
            &project,
            "--json",
            "Refactor parser",
        ],
        &[("FAKE_PROVIDER", "workbuddy")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.steps[0].agent, ProviderId::Workbuddy);
    assert!(
        record.steps[0]
            .final_response
            .as_deref()
            .unwrap()
            .contains("FAKE workbuddy response")
    );
    let usage = record.steps[0].usage.as_ref().unwrap();
    assert_eq!(usage.input_tokens, Some(35));
    assert_eq!(usage.output_tokens, Some(12));
    assert_eq!(usage.cost_usd, Some(0.0015));
}

#[test]
fn run_single_zcode_works_end_to_end() {
    let env = TestEnv::new("run-zcode");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "glm",
            "--project",
            &project,
            "--json",
            "Optimize SQL query",
        ],
        &[("FAKE_PROVIDER", "zcode")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.steps[0].agent, ProviderId::Zcode);
    assert!(
        record.steps[0]
            .final_response
            .as_deref()
            .unwrap()
            .contains("FAKE zcode response")
    );
    let usage = record.steps[0].usage.as_ref().unwrap();
    assert_eq!(usage.input_tokens, Some(50));
    assert_eq!(usage.output_tokens, Some(20));
}

#[test]
fn run_single_kimi_works_end_to_end() {
    let env = TestEnv::new("run-kimi");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "kimi",
            "--project",
            &project,
            "--json",
            "Summarize architecture",
        ],
        &[("FAKE_PROVIDER", "kimi")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.steps[0].agent, ProviderId::Kimi);
    assert!(
        record.steps[0]
            .final_response
            .as_deref()
            .unwrap()
            .contains("FAKE kimi response")
    );
    let usage = record.steps[0].usage.as_ref().unwrap();
    assert_eq!(usage.input_tokens, Some(60));
    assert_eq!(usage.output_tokens, Some(22));
}

#[test]
fn run_single_qwen_works_end_to_end() {
    let env = TestEnv::new("run-qwen");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "qwen",
            "--project",
            &project,
            "--json",
            "Generate unit tests",
        ],
        &[("FAKE_PROVIDER", "qwen")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.steps[0].agent, ProviderId::Qwen);
    assert!(
        record.steps[0]
            .final_response
            .as_deref()
            .unwrap()
            .contains("FAKE qwen response")
    );
    let usage = record.steps[0].usage.as_ref().unwrap();
    assert_eq!(usage.input_tokens, Some(75));
    assert_eq!(usage.output_tokens, Some(28));
    assert_eq!(usage.cached_input_tokens, Some(5));
}

#[test]
fn run_single_copilot_works_end_to_end() {
    let env = TestEnv::new("run-copilot");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "copilot",
            "--project",
            &project,
            "--json",
            "Inspect PR diff",
        ],
        &[("FAKE_PROVIDER", "copilot")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.steps[0].agent, ProviderId::Copilot);
    assert!(
        record.steps[0]
            .final_response
            .as_deref()
            .unwrap()
            .contains("FAKE copilot response")
    );
    let usage = record.steps[0].usage.as_ref().unwrap();
    assert_eq!(usage.input_tokens, Some(85));
    assert_eq!(usage.output_tokens, Some(30));
}

#[test]
fn run_single_aider_works_end_to_end() {
    let env = TestEnv::new("run-aider");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "aider",
            "--project",
            &project,
            "--json",
            "Add docstrings",
        ],
        &[("FAKE_PROVIDER", "aider")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.steps[0].agent, ProviderId::Aider);
    assert!(
        record.steps[0]
            .final_response
            .as_deref()
            .unwrap()
            .contains("FAKE aider response")
    );
}

#[test]
fn run_single_cline_works_end_to_end() {
    let env = TestEnv::new("run-cline");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "cline",
            "--project",
            &project,
            "--json",
            "Fix failing test",
        ],
        &[("FAKE_PROVIDER", "cline")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.steps[0].agent, ProviderId::Cline);
    assert!(
        record.steps[0]
            .final_response
            .as_deref()
            .unwrap()
            .contains("FAKE cline response")
    );
    let usage = record.steps[0].usage.as_ref().unwrap();
    assert_eq!(usage.input_tokens, Some(70));
    assert_eq!(usage.output_tokens, Some(25));
    assert_eq!(usage.cost_usd, Some(0.0025));
}

#[test]
fn run_single_goose_works_end_to_end() {
    let env = TestEnv::new("run-goose");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "goose",
            "--project",
            &project,
            "--json",
            "Audit CI config",
        ],
        &[("FAKE_PROVIDER", "goose")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.steps[0].agent, ProviderId::Goose);
    assert!(
        record.steps[0]
            .final_response
            .as_deref()
            .unwrap()
            .contains("FAKE goose response")
    );
    let usage = record.steps[0].usage.as_ref().unwrap();
    assert_eq!(usage.input_tokens, Some(45));
    assert_eq!(usage.output_tokens, Some(16));
}

#[test]
fn run_single_vibe_works_end_to_end() {
    let env = TestEnv::new("run-vibe");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "mistral",
            "--project",
            &project,
            "--json",
            "Clean up imports",
        ],
        &[("FAKE_PROVIDER", "vibe")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.steps[0].agent, ProviderId::Vibe);
    assert!(
        record.steps[0]
            .final_response
            .as_deref()
            .unwrap()
            .contains("FAKE vibe response")
    );
    let usage = record.steps[0].usage.as_ref().unwrap();
    assert_eq!(usage.input_tokens, Some(52));
    assert_eq!(usage.output_tokens, Some(17));
}

#[test]
fn run_single_roo_works_end_to_end() {
    let env = TestEnv::new("run-roo");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "roo-code",
            "--project",
            &project,
            "--json",
            "Refactor module",
        ],
        &[("FAKE_PROVIDER", "roo")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.steps[0].agent, ProviderId::Roo);
    assert!(
        record.steps[0]
            .final_response
            .as_deref()
            .unwrap()
            .contains("FAKE roo response")
    );
    let usage = record.steps[0].usage.as_ref().unwrap();
    assert_eq!(usage.input_tokens, Some(72));
    assert_eq!(usage.output_tokens, Some(24));
    assert_eq!(usage.cost_usd, Some(0.0019));
}

#[test]
fn run_single_kilo_works_end_to_end() {
    let env = TestEnv::new("run-kilo");
    env.set_project_config(&fake_config(json!({})));
    let project = env.project_arg();

    let out = env.run_with_env(
        &[
            "run",
            "--agent",
            "kilocode",
            "--project",
            &project,
            "--json",
            "Fix build script",
        ],
        &[("FAKE_PROVIDER", "kilo")],
    );
    assert_eq!(out.status.code(), Some(0), "{}", describe(&out));
    let record = stdout_record(&out);
    assert_eq!(record.steps[0].agent, ProviderId::Kilo);
    assert!(
        record.steps[0]
            .final_response
            .as_deref()
            .unwrap()
            .contains("FAKE kilo response")
    );
    let usage = record.steps[0].usage.as_ref().unwrap();
    assert_eq!(usage.input_tokens, Some(95));
    assert_eq!(usage.output_tokens, Some(32));
    assert_eq!(usage.cost_usd, Some(0.0028));
}
