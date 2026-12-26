//! Фейковый CLI-агент для интеграционных тестов VYNX.
//!
//! Собирается тестами через `rustc` без внешних зависимостей. Определяет, кого
//! изображает, по аргументам, которые передаёт адаптер VYNX:
//!   * codex    — первый аргумент `exec`;
//!   * gemini   — есть аргумент `--prompt=...`;
//!   * opencode — первый аргумент `run`.
//!
//! Управление поведением через переменные окружения:
//!   FAKE_LOG            — файл, куда дописывается JSON-строка о каждом вызове;
//!   FAKE_MODE           — ok | quota | auth | exit1 | empty | sleep | malformed | plain | missing
//!                         (по умолчанию ok);
//!                         malformed — битый JSON при коде 0, plain — обычный текст,
//!                         missing — структурированный вывод без итогового ответа;
//!   FAKE_VERSION        — строка, которую печатает `--version` (по умолчанию `fake-agent 1.0.0`);
//!   FAKE_FAIL_PROVIDER  — если задан, режим из FAKE_FAIL_MODE применяется только к нему;
//!   FAKE_FAIL_MODE      — режим сбоя для FAKE_FAIL_PROVIDER;
//!   FAKE_WRITE_FILE     — файл в папке проекта, который «меняет» Codex в режиме
//!                         workspace-write / danger-full-access;
//!   FAKE_WRITE_CONTENT  — содержимое этого файла;
//!   FAKE_WRITE_FILE_<PROVIDER> / FAKE_WRITE_CONTENT_<PROVIDER> — то же самое для
//!                         конкретного провайдера (CODEX, GEMINI, OPENCODE);
//!                         запись происходит только при праве на изменения;
//!   FAKE_SLEEP_MS       — задержка в миллисекундах перед ответом (общая);
//!   FAKE_SLEEP_<PROVIDER>_MS — задержка для конкретного провайдера.
//!
//! Специальный аргумент `--vynx-fake-sleep` заставляет агента спать 30 секунд
//! (используется в тесте отмены).
//!
//! Аргументы `--vynx-fake-spawn <файл-маркер> [--vynx-fake-delay-ms <мс>]`
//! заставляют агента запустить фонового потомка, который через задержку
//! (по умолчанию 700 мс) пишет маркер. Если дерево процессов остановлено
//! правильно, маркер не появляется.

use std::env;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();

    // Фоновый потомок: спит и пишет маркер, если его не убили вместе с родителем.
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

    // Проверка доступности из VYNX: `fake-agent --version`.
    if args.iter().any(|arg| arg == "--version") {
        println!(
            "{}",
            env::var("FAKE_VERSION").unwrap_or_else(|_| "fake-agent 1.0.0".to_string())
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

    // Режим работы: общий FAKE_MODE или отдельный FAKE_FAIL_MODE для одного провайдера.
    let global_mode = env::var("FAKE_MODE").unwrap_or_else(|_| "ok".to_string());
    let mode = match env::var("FAKE_FAIL_PROVIDER") {
        Ok(fail_provider) if fail_provider == provider => {
            env::var("FAKE_FAIL_MODE").unwrap_or(global_mode)
        }
        Ok(_) => "ok".to_string(),
        Err(_) => global_mode,
    };

    // Запустить фонового потомка, который переживёт родителя, если VYNX
    // не завершает дерево процессов.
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
            // Сигнал тесту, что потомок уже запущен и его точно нужно убить.
            let _ = fs::write(format!("{marker}.started"), "started\n");
        }
    }

    // Специальный флаг из extra_args для теста отмены.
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
            println!("обычный текст от фейкового агента {provider} (не JSON)");
            return ExitCode::SUCCESS;
        }
        "missing" => {
            emit_missing_answer(&provider);
            return ExitCode::SUCCESS;
        }
        _ => {}
    }

    // «Изменение файла» агентом: только с правом записи в проект.
    let writable = match provider.as_str() {
        "codex" => args.windows(2).any(|pair| {
            pair[0] == "--sandbox"
                && (pair[1] == "workspace-write" || pair[1] == "danger-full-access")
        }),
        "gemini" => args.iter().any(|arg| {
            arg == "--approval-mode=auto_edit" || arg == "--approval-mode=yolo"
        }),
        "opencode" => !args.windows(2).any(|pair| pair == ["--agent", "plan"]),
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
            .unwrap_or_else(|| "изменено фейковым агентом\n".to_string());
        if fs::write(&path, content).is_ok() {
            written_file = Some(relative);
        }
    }

    eprintln!("fake progress: {provider}: начинаю работу");

    match provider.as_str() {
        "codex" => emit_codex(&args, &stdin_text, written_file.as_deref()),
        "gemini" => emit_gemini(&args, written_file.as_deref()),
        "opencode" => emit_opencode(&args, written_file.as_deref()),
        other => {
            eprintln!("fake agent: неизвестный провайдер {other}");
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
        "gemini" => println!("{{\"session_id\":\"fake-gemini\",\"stats\":{{}}}}"),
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
    if args.first().map(String::as_str) == Some("exec") {
        "codex".to_string()
    } else if args.iter().any(|arg| arg.starts_with("--prompt=")) {
        "gemini".to_string()
    } else if args.first().map(String::as_str) == Some("run") {
        "opencode".to_string()
    } else {
        "unknown".to_string()
    }
}

fn prompt_from_args<'a>(args: &'a [String], prefix: &str) -> &'a str {
    args.iter()
        .find_map(|arg| arg.strip_prefix(prefix))
        .unwrap_or("")
}

fn opencode_prompt(args: &[String]) -> String {
    match args.iter().position(|arg| arg == "--") {
        Some(index) => args[index + 1..].join(" "),
        None => String::new(),
    }
}

fn emit_codex(args: &[String], stdin_text: &str, written_file: Option<&str>) {
    let answer = format!(
        "FAKE codex ответ. Задача (stdin): {}",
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
    eprintln!("fake progress: codex: аргументы {}", args_json.join(" "));
}

fn emit_gemini(args: &[String], written_file: Option<&str>) {
    let prompt = prompt_from_args(args, "--prompt=");
    let answer = format!("FAKE gemini ответ. Задача: {prompt}");
    if let Some(path) = written_file {
        eprintln!("fake note: gemini изменил файл {path}");
    }
    println!(
        "{{\"session_id\":\"fake-gemini\",\"response\":{},\"stats\":{{\"models\":{{\"gemini-fake\":{{\"tokens\":{{\"input\":50,\"candidates\":10,\"total\":60,\"cached\":5}}}}}}}}}}",
        json_string(&answer)
    );
}

fn emit_opencode(args: &[String], written_file: Option<&str>) {
    let prompt = opencode_prompt(args);
    let answer = format!("FAKE opencode ответ. Задача: {prompt}");
    if let Some(path) = written_file {
        eprintln!("fake note: opencode изменил файл {path}");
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
