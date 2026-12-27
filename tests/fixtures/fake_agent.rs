//! Fake CLI agent for VYNX integration tests.
//!
//! Compiled by tests via `rustc` without external dependencies. Detects which
//! provider it is impersonating from the arguments passed by the VYNX adapter:
//!   * codex       — first argument is `exec`;
//!   * antigravity — has `--output-format json` / `-p`;
//!   * opencode    — first argument is `run`.
//!
//! Controlled via environment variables:
//!   FAKE_LOG            — file where a JSON line is appended for each call;
//!   FAKE_MODE           — ok | quota | auth | exit1 | empty | sleep | malformed | plain | missing
//!                         (default: ok);
//!                         malformed — broken JSON with exit code 0, plain — plain text,
//!                         missing — structured output without a final answer;
//!   FAKE_VERSION        — string printed for `--version` (default: `fake-agent 2.0.0`);
//!   FAKE_FAIL_PROVIDER  — if set, FAKE_FAIL_MODE applies only to this provider;
//!   FAKE_FAIL_MODE      — failure mode for FAKE_FAIL_PROVIDER;
//!   FAKE_WRITE_FILE     — file in the project directory modified by Codex in
//!                         workspace-write / danger-full-access mode;
//!   FAKE_WRITE_CONTENT  — content written to that file;
//!   FAKE_WRITE_FILE_<PROVIDER> / FAKE_WRITE_CONTENT_<PROVIDER> — same for a
//!                         specific provider (CODEX, ANTIGRAVITY, OPENCODE);
//!                         writing occurs only when write access is granted;
//!   FAKE_SLEEP_MS       — delay in milliseconds before responding (global);
//!   FAKE_SLEEP_<PROVIDER>_MS — delay for a specific provider.
//!
//! The special argument `--vynx-fake-sleep` makes the agent sleep for 30 seconds
//! (used in cancellation tests).
//!
//! Arguments `--vynx-fake-spawn <marker-file> [--vynx-fake-delay-ms <ms>]`
//! spawn a background grandchild process that writes the marker after a delay
//! (default 700 ms). If the process tree is terminated properly, the marker
//! never appears.

use std::env;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();

    // Background grandchild: sleeps and writes the marker if not killed with its parent.
    if args.first().map(String::as_str) == Some("--vynx-fake-grandchild") {
        let marker = args.get(1).cloned().unwrap_or_default();
        let delay_ms = args
            .get(2)
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(700);
        thread::sleep(Duration::from_millis(delay_ms));
        if !marker.is_empty() {
            let _ = fs::write(&marker, "alive\n");
        }
        return ExitCode::SUCCESS;
    }

    // Availability probe from VYNX: `fake-agent --version`.
    if args.iter().any(|arg| arg == "--version") {
        println!(
            "{}",
            env::var("FAKE_VERSION").unwrap_or_else(|_| "fake-agent 2.0.0".to_string())
        );
        return ExitCode::SUCCESS;
    }

    let mut stdin_text = String::new();
    let _ = std::io::stdin().read_to_string(&mut stdin_text);

    let provider = detect_provider(&args);
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));

    if let Ok(path) = env::var("FAKE_LOG") {
        append_log(&path, &provider, &args, &cwd, &stdin_text);
    }

    // Execution mode: global FAKE_MODE or per-provider FAKE_FAIL_MODE.
    let global_mode = env::var("FAKE_MODE").unwrap_or_else(|_| "ok".to_string());
    let mode = match env::var("FAKE_FAIL_PROVIDER") {
        Ok(fail_provider) if fail_provider == provider => {
            env::var("FAKE_FAIL_MODE").unwrap_or(global_mode)
        }
        Ok(_) => "ok".to_string(),
        Err(_) => global_mode,
    };

    // Spawn a background grandchild that will outlive the parent if VYNX
    // fails to terminate the process tree.
    if let Some(index) = args.iter().position(|arg| arg == "--vynx-fake-spawn")
        && let Some(marker) = args.get(index + 1)
        && let Ok(exe) = env::current_exe()
    {
        let delay_ms = args
            .iter()
            .position(|arg| arg == "--vynx-fake-delay-ms")
            .and_then(|position| args.get(position + 1))
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(700);
        let spawned = std::process::Command::new(exe)
            .arg("--vynx-fake-grandchild")
            .arg(marker)
            .arg(delay_ms.to_string())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        if spawned.is_ok() {
            // Signal to the test that the grandchild has started and must be killed.
            let _ = fs::write(format!("{marker}.started"), "started\n");
        }
    }

    // Special extra_args flag for cancellation tests.
    if args.iter().any(|arg| arg == "--vynx-fake-sleep") || mode == "sleep" {
        thread::sleep(Duration::from_secs(30));
    } else {
        let key = format!("FAKE_SLEEP_{}_MS", provider.to_uppercase());
        let delay_ms = env::var(&key)
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .or_else(|| env::var("FAKE_SLEEP_MS").ok().and_then(|v| v.parse::<u64>().ok()))
            .unwrap_or(0);
        if delay_ms > 0 {
            thread::sleep(Duration::from_millis(delay_ms));
        }
    }

    match mode.as_str() {
        "quota" => {
            eprintln!("Error: 429 Too Many Requests — usage limit reached, resets at 5pm");
            return ExitCode::from(1);
        }
        "auth" => {
            eprintln!("Not logged in. Please log in and try again.");
            return ExitCode::from(1);
        }
        "exit1" => {
            eprintln!("boom: fake failure without classification");
            return ExitCode::from(1);
        }
        "empty" => {
            return ExitCode::SUCCESS;
        }
        "malformed" => {
            println!("{{\"type\":\"item.completed\",\"broken\":");
            return ExitCode::SUCCESS;
        }
        "plain" => {
            println!("plain text from fake agent {provider} (not JSON)");
            return ExitCode::SUCCESS;
        }
        "missing" => {
            emit_missing_answer(&provider);
            return ExitCode::SUCCESS;
        }
        _ => {}
    }

    // Simulated file edit by the agent: only allowed with write access to the project.
    let writable = match provider.as_str() {
        "codex" => args.windows(2).any(|pair| {
            pair[0] == "--sandbox"
                && (pair[1] == "workspace-write" || pair[1] == "danger-full-access")
        }),
        "antigravity" => {
            args.windows(2)
                .any(|pair| pair[0] == "--mode" && pair[1] == "accept-edits")
                || args.iter().any(|arg| arg == "--dangerously-skip-permissions")
        }
        "claude" | "workbuddy" => {
            args.windows(2)
                .any(|pair| pair[0] == "--permission-mode" && pair[1] == "acceptEdits")
                || args.iter().any(|arg| arg == "--dangerously-skip-permissions")
        }
        "opencode" => !args.windows(2).any(|pair| pair == ["--agent", "plan"]),
        "zcode" => args
            .windows(2)
            .any(|pair| pair[0] == "--mode" && (pair[1] == "auto-edit" || pair[1] == "yolo")),
        "kimi" => !args.iter().any(|arg| arg == "--plan"),
        "qwen" => {
            args.windows(2)
                .any(|pair| pair[0] == "--approval-mode" && pair[1] == "auto-edit")
                || args.iter().any(|arg| arg == "--yolo")
        }
        "copilot" => {
            args.windows(2)
                .any(|pair| pair[0] == "--allow-tool" && pair[1] == "write")
                || args.iter().any(|arg| arg == "--allow-all")
        }
        "aider" => args
            .windows(2)
            .any(|pair| pair[0] == "--chat-mode" && pair[1] == "code"),
        "cline" => !args.iter().any(|arg| arg == "-p"),
        "goose" => env::var("GOOSE_MODE").ok().as_deref() != Some("chat"),
        "vibe" => {
            args.windows(2)
                .any(|pair| pair[0] == "--agent" && pair[1] == "accept-edits")
                || args.iter().any(|arg| arg == "--auto-approve")
        }
        "roo" => args.windows(2).any(|pair| pair == ["--mode", "code"]),
        "kilo" => args.windows(2).any(|pair| pair == ["--mode", "code"]),
        _ => false,
    };
    let provider_key = provider.to_uppercase();
    let (file_env, content_env, content_default) = (
        format!("FAKE_WRITE_FILE_{provider_key}"),
        format!("FAKE_WRITE_CONTENT_{provider_key}"),
        if provider == "codex" {
            Some("FAKE_WRITE_CONTENT")
        } else {
            None
        },
    );
    let relative = env::var(&file_env)
        .ok()
        .or_else(|| if provider == "codex" { env::var("FAKE_WRITE_FILE").ok() } else { None })
        .unwrap_or_default();
    let mut written_file: Option<String> = None;
    if writable && !relative.is_empty() {
        let path = cwd.join(&relative);
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let content = env::var(&content_env)
            .ok()
            .or_else(|| content_default.and_then(|key| env::var(key).ok()))
            .unwrap_or_else(|| "modified by fake agent\n".to_string());
        if fs::write(&path, content).is_ok() {
            written_file = Some(relative);
        }
    }

    eprintln!("fake progress: {provider}: starting work");

    match provider.as_str() {
        "codex" => emit_codex(&args, &stdin_text, written_file.as_deref()),
        "antigravity" => emit_antigravity(&args, written_file.as_deref()),
        "opencode" => emit_opencode(&args, written_file.as_deref()),
        "claude" => emit_claude(&args, written_file.as_deref()),
        "workbuddy" => emit_workbuddy(&args, written_file.as_deref()),
        "zcode" => emit_zcode(&args, written_file.as_deref()),
        "kimi" => emit_kimi(&args, written_file.as_deref()),
        "qwen" => emit_qwen(&args, written_file.as_deref()),
        "copilot" => emit_copilot(&args, written_file.as_deref()),
        "aider" => emit_aider(&args, written_file.as_deref()),
        "cline" => emit_cline(&args, written_file.as_deref()),
        "goose" => emit_goose(&args, written_file.as_deref()),
        "vibe" => emit_vibe(&args, written_file.as_deref()),
        "roo" => emit_roo(&args, written_file.as_deref()),
        "kilo" => emit_kilo(&args, written_file.as_deref()),
        other => {
            eprintln!("fake agent: unknown provider {other}");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}

fn emit_missing_answer(provider: &str) {
    match provider {
        "codex" => {
            println!("{{\"type\":\"thread.started\",\"thread_id\":\"fake-thread\"}}");
            println!(
                "{{\"type\":\"turn.completed\",\"usage\":{{\"input_tokens\":5,\"output_tokens\":0}}}}"
            );
        }
        "antigravity" => println!(
            "{{\"conversation_id\":\"fake-antigravity\",\"status\":\"SUCCESS\",\"response\":\"\",\"usage\":{{}}}}"
        ),
        "claude" | "workbuddy" => println!("{{\"type\":\"result\",\"is_error\":false,\"result\":\"\"}}"),
        "zcode" => println!("{{\"sessionId\":\"fake-zcode\",\"response\":\"\"}}"),
        "kimi" => println!("{{\"type\":\"result\",\"result\":\"\"}}"),
        "qwen" => println!("{{\"response\":\"\"}}"),
        "copilot" => println!("{{\"result\":\"\"}}"),
        "aider" => println!(""),
        "cline" => println!("{{\"type\":\"say\",\"say\":\"completion_result\",\"text\":\"\"}}"),
        "goose" => println!("{{\"messages\":[]}}"),
        "vibe" => println!("{{\"response\":\"\"}}"),
        "roo" => println!("{{\"result\":\"\"}}"),
        "kilo" => println!("{{\"type\":\"say\",\"say\":\"completion_result\",\"text\":\"\"}}"),
        "opencode" => {
            println!("{{\"type\":\"step_start\",\"part\":{{\"type\":\"step-start\"}}}}");
            println!(
                "{{\"type\":\"step_finish\",\"part\":{{\"type\":\"step-finish\",\"reason\":\"stop\"}}}}"
            );
        }
        _ => {}
    }
}

fn detect_provider(args: &[String]) -> String {
    if let Ok(explicit) = env::var("FAKE_PROVIDER") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return trimmed.to_ascii_lowercase();
        }
    }
    if args.first().map(String::as_str) == Some("exec") {
        "codex".to_string()
    } else if args
        .iter()
        .any(|arg| arg == "--permission-mode" || arg.starts_with("--permission-mode="))
    {
        "claude".to_string()
    } else if args.iter().any(|arg| {
        arg == "-p"
            || arg == "--print"
            || arg == "--prompt"
            || arg.starts_with("--prompt=")
            || arg == "--output-format"
            || arg.starts_with("--output-format=")
    }) {
        "antigravity".to_string()
    } else if args.first().map(String::as_str) == Some("run") {
        "opencode".to_string()
    } else {
        "unknown".to_string()
    }
}

fn antigravity_prompt(args: &[String]) -> String {
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if matches!(arg.as_str(), "-p" | "--print" | "--prompt") {
            return args.get(index + 1).cloned().unwrap_or_default();
        }
        if let Some(prompt) = arg.strip_prefix("--prompt=") {
            return prompt.to_string();
        }
        index += 1;
    }
    String::new()
}

fn opencode_prompt(args: &[String]) -> String {
    match args.iter().position(|arg| arg == "--") {
        Some(index) => args[index + 1..].join(" "),
        None => String::new(),
    }
}

fn emit_codex(args: &[String], stdin_text: &str, written_file: Option<&str>) {
    let answer = format!(
        "FAKE codex response. Task (stdin): {}",
        stdin_text.trim()
    );
    let args_json: Vec<String> = args.iter().map(|arg| json_string(arg)).collect();

    println!("{{\"type\":\"thread.started\",\"thread_id\":\"fake-thread\"}}");
    println!("{{\"type\":\"turn.started\"}}");
    println!(
        "{{\"type\":\"item.started\",\"item\":{{\"id\":\"i1\",\"type\":\"command_execution\",\"command\":\"cargo test\",\"status\":\"in_progress\"}}}}"
    );
    println!(
        "{{\"type\":\"item.completed\",\"item\":{{\"id\":\"i1\",\"type\":\"command_execution\",\"command\":\"cargo test\",\"exit_code\":0,\"status\":\"completed\"}}}}"
    );
    if let Some(path) = written_file {
        println!(
            "{{\"type\":\"item.completed\",\"item\":{{\"id\":\"i2\",\"type\":\"file_change\",\"changes\":[{{\"path\":{},\"kind\":\"add\"}}],\"status\":\"completed\"}}}}",
            json_string(path)
        );
    }
    println!(
        "{{\"type\":\"item.completed\",\"item\":{{\"id\":\"i3\",\"type\":\"agent_message\",\"text\":{}}}}}",
        json_string(&answer)
    );
    println!(
        "{{\"type\":\"turn.completed\",\"usage\":{{\"input_tokens\":100,\"cached_input_tokens\":10,\"output_tokens\":20}}}}"
    );
    eprintln!("fake progress: codex: args {}", args_json.join(" "));
}

fn emit_antigravity(args: &[String], written_file: Option<&str>) {
    let prompt = antigravity_prompt(args);
    let answer = format!("FAKE antigravity response. Task: {prompt}");
    if let Some(path) = written_file {
        eprintln!("fake note: antigravity modified file {path}");
    }
    println!(
        "{{\"conversation_id\":\"fake-antigravity\",\"status\":\"SUCCESS\",\"response\":{},\"usage\":{{\"input_tokens\":50,\"output_tokens\":10,\"thinking_tokens\":5,\"cache_read_tokens\":5,\"total_tokens\":60}}}}",
        json_string(&answer)
    );
}

fn emit_claude(args: &[String], written_file: Option<&str>) {
    let prompt = antigravity_prompt(args);
    let answer = format!("FAKE claude response. Task: {prompt}");
    if let Some(path) = written_file {
        eprintln!("fake note: claude modified file {path}");
    }
    println!(
        "{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":{},\"total_cost_usd\":0.002,\"usage\":{{\"input_tokens\":40,\"output_tokens\":15,\"cache_read_input_tokens\":4}}}}",
        json_string(&answer)
    );
}

fn emit_workbuddy(args: &[String], written_file: Option<&str>) {
    let prompt = antigravity_prompt(args);
    let answer = format!("FAKE workbuddy response. Task: {prompt}");
    if let Some(path) = written_file {
        eprintln!("fake note: workbuddy modified file {path}");
    }
    println!(
        "{{\"type\":\"result\",\"is_error\":false,\"result\":{},\"total_cost_usd\":0.0015,\"usage\":{{\"input_tokens\":35,\"output_tokens\":12}}}}",
        json_string(&answer)
    );
}

fn emit_zcode(args: &[String], written_file: Option<&str>) {
    let prompt = antigravity_prompt(args);
    let answer = format!("FAKE zcode response. Task: {prompt}");
    if let Some(path) = written_file {
        eprintln!("fake note: zcode modified file {path}");
    }
    println!(
        "{{\"sessionId\":\"fake-zcode\",\"response\":{},\"usage\":{{\"prompt_tokens\":50,\"completion_tokens\":20}}}}",
        json_string(&answer)
    );
}

fn emit_kimi(args: &[String], written_file: Option<&str>) {
    let prompt = antigravity_prompt(args);
    let answer = format!("FAKE kimi response. Task: {prompt}");
    if let Some(path) = written_file {
        eprintln!("fake note: kimi modified file {path}");
    }
    println!("{{\"type\":\"tool_use\",\"name\":\"read_file\"}}");
    println!(
        "{{\"type\":\"result\",\"result\":{},\"usage\":{{\"input_tokens\":60,\"output_tokens\":22}}}}",
        json_string(&answer)
    );
}

fn emit_qwen(args: &[String], written_file: Option<&str>) {
    let prompt = antigravity_prompt(args);
    let answer = format!("FAKE qwen response. Task: {prompt}");
    if let Some(path) = written_file {
        eprintln!("fake note: qwen modified file {path}");
    }
    println!(
        "{{\"response\":{},\"stats\":{{\"models\":{{\"qwen3-coder-plus\":{{\"tokens\":{{\"prompt\":75,\"candidates\":28,\"cached\":5,\"total\":103}}}}}}}}}}",
        json_string(&answer)
    );
}

fn emit_copilot(args: &[String], written_file: Option<&str>) {
    let prompt = antigravity_prompt(args);
    let answer = format!("FAKE copilot response. Task: {prompt}");
    if let Some(path) = written_file {
        eprintln!("fake note: copilot modified file {path}");
    }
    println!(
        "{{\"result\":{},\"usage\":{{\"input_tokens\":85,\"output_tokens\":30}}}}",
        json_string(&answer)
    );
}

fn flag_value(args: &[String], flag: &str) -> String {
    let mut index = 0;
    while index < args.len() {
        if args[index] == flag {
            return args.get(index + 1).cloned().unwrap_or_default();
        }
        index += 1;
    }
    String::new()
}

fn emit_aider(args: &[String], written_file: Option<&str>) {
    let prompt = flag_value(args, "--message");
    if let Some(path) = written_file {
        eprintln!("fake note: aider modified file {path}");
    }
    println!("FAKE aider response. Task: {prompt}");
}

fn emit_cline(args: &[String], written_file: Option<&str>) {
    let prompt = opencode_prompt(args);
    let answer = format!("FAKE cline response. Task: {prompt}");
    if let Some(path) = written_file {
        eprintln!("fake note: cline modified file {path}");
    }
    println!("{{\"type\":\"say\",\"say\":\"tool\",\"tool\":\"read_file\"}}");
    println!(
        "{{\"type\":\"say\",\"say\":\"completion_result\",\"text\":{},\"tokensIn\":70,\"tokensOut\":25,\"cost\":0.0025}}",
        json_string(&answer)
    );
}

fn emit_goose(args: &[String], written_file: Option<&str>) {
    let prompt = flag_value(args, "--text");
    let answer = format!("FAKE goose response. Task: {prompt}");
    if let Some(path) = written_file {
        eprintln!("fake note: goose modified file {path}");
    }
    println!(
        "{{\"messages\":[{{\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":{}}}]}}],\"usage\":{{\"input_tokens\":45,\"output_tokens\":16}}}}",
        json_string(&answer)
    );
}

fn emit_vibe(args: &[String], written_file: Option<&str>) {
    let prompt = antigravity_prompt(args);
    let answer = format!("FAKE vibe response. Task: {prompt}");
    if let Some(path) = written_file {
        eprintln!("fake note: vibe modified file {path}");
    }
    println!(
        "{{\"response\":{},\"usage\":{{\"prompt_tokens\":52,\"completion_tokens\":17}}}}",
        json_string(&answer)
    );
}

fn emit_roo(args: &[String], written_file: Option<&str>) {
    let prompt = antigravity_prompt(args);
    let answer = format!("FAKE roo response. Task: {prompt}");
    if let Some(path) = written_file {
        eprintln!("fake note: roo modified file {path}");
    }
    println!(
        "{{\"result\":{},\"cost_usd\":0.0019,\"usage\":{{\"input_tokens\":72,\"output_tokens\":24}}}}",
        json_string(&answer)
    );
}

fn emit_kilo(args: &[String], written_file: Option<&str>) {
    let prompt = opencode_prompt(args);
    let answer = format!("FAKE kilo response. Task: {prompt}");
    if let Some(path) = written_file {
        eprintln!("fake note: kilo modified file {path}");
    }
    println!("{{\"type\":\"tool\",\"tool\":\"apply_diff\"}}");
    println!(
        "{{\"type\":\"say\",\"say\":\"completion_result\",\"text\":{},\"tokensIn\":95,\"tokensOut\":32,\"cost\":0.0028}}",
        json_string(&answer)
    );
}

fn emit_opencode(args: &[String], written_file: Option<&str>) {
    let prompt = opencode_prompt(args);
    let answer = format!("FAKE opencode response. Task: {prompt}");
    if let Some(path) = written_file {
        eprintln!("fake note: opencode modified file {path}");
    }
    println!("{{\"type\":\"step_start\",\"part\":{{\"type\":\"step-start\"}}}}");
    println!(
        "{{\"type\":\"tool_use\",\"part\":{{\"type\":\"tool\",\"tool\":\"read\",\"state\":{{\"status\":\"running\"}}}}}}"
    );
    println!(
        "{{\"type\":\"tool_use\",\"part\":{{\"type\":\"tool\",\"tool\":\"read\",\"state\":{{\"status\":\"completed\"}}}}}}"
    );
    println!(
        "{{\"type\":\"text\",\"part\":{{\"type\":\"text\",\"text\":{}}}}}",
        json_string(&answer)
    );
    println!(
        "{{\"type\":\"step_finish\",\"part\":{{\"type\":\"step-finish\",\"reason\":\"stop\",\"cost\":0.001,\"tokens\":{{\"input\":30,\"output\":10,\"cache\":{{\"read\":2,\"write\":0}}}}}}}}"
    );
}

fn append_log(path: &str, provider: &str, args: &[String], cwd: &PathBuf, stdin_text: &str) {
    let args_json: Vec<String> = args.iter().map(|arg| json_string(arg)).collect();
    let line = format!(
        "{{\"provider\":{},\"args\":[{}],\"cwd\":{},\"stdin\":{}}}",
        json_string(provider),
        args_json.join(","),
        json_string(&cwd.to_string_lossy()),
        json_string(stdin_text)
    );
    if let Some(parent) = PathBuf::from(path).parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{line}");
    }
}

fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}
