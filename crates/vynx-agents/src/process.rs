use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, watch};
use vynx_core::config::ProviderConfig;
use vynx_core::{AccessMode, FailureKind, ProviderId, RunStatus, Usage};

use crate::adapter::{AgentError, InvocationContext, VersionCompatibility};
use crate::adapter_for;
use crate::classify::classify_failure;
use crate::install::{agent_command, managed_binary};
use crate::parser::{AgentEvent, clean_text, shorten, strip_ansi};
use crate::process_tree::ProcessTree;

/// Максимум байт stdout/stderr, которые VYNX держит в памяти для одного шага.
/// Логи на диске обрезаются с явной пометкой, если лимит превышен.
pub const MAX_CAPTURE_BYTES: usize = 16 * 1024 * 1024;

/// Сколько ждём `--version` при проверке агента.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Сколько ждём закрытия потоков после завершения процесса.
const PIPE_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

/// Лимит времени на один шаг агента по умолчанию, если он не задан
/// в конфиге и не передан через `--timeout`.
pub const DEFAULT_STEP_TIMEOUT_SECS: u64 = 600;

/// Результат проверки установленного CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderStatus {
    pub provider: ProviderId,
    /// Команда или путь, который VYNX искал (из конфига или по умолчанию).
    pub requested: String,
    /// Найденный исполняемый файл.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary: Option<String>,
    /// Найден и успешно ответил на `--version`.
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Как войти через официальный CLI (VYNX не хранит токены).
    pub login_hint: String,
    /// Предупреждение проверки (например, версию CLI не удалось распознать).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// Событие хода работы агента для интерфейса (CLI сейчас, Studio позже).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunEvent {
    Agent {
        provider: ProviderId,
        event: AgentEvent,
    },
    Stderr {
        provider: ProviderId,
        line: String,
    },
}

/// Параметры запуска одного агента.
#[derive(Debug, Clone)]
pub struct AgentRunRequest {
    pub provider: ProviderId,
    pub project: PathBuf,
    pub prompt: String,
    pub access: AccessMode,
    pub config: ProviderConfig,
    /// Модель из `--model`; перекрывает `config.model`.
    pub model_override: Option<String>,
    /// Режим совместимости: принимать обычный текст stdout как ответ,
    /// если CLI не дал структурированного ответа.
    pub plain_text: bool,
    /// Лимит времени на шаг в секундах (минимум 1). По истечении агент
    /// и всё его дерево процессов останавливаются, шаг получает `Timeout`.
    pub timeout_secs: u64,
    /// Папка для `stdout.log` и `stderr.log` этого шага.
    pub log_dir: PathBuf,
    /// Сигнал остановки: `true` — остановить процесс.
    pub cancel: watch::Receiver<bool>,
    /// Канал событий; если получатель отключён, запуск продолжается.
    pub events: Option<mpsc::UnboundedSender<RunEvent>>,
}

/// Итог одного шага.
#[derive(Debug, Clone)]
pub struct StepOutcome {
    pub status: RunStatus,
    pub exit_code: Option<i32>,
    pub final_response: Option<String>,
    pub error: Option<String>,
    pub failure_kind: Option<FailureKind>,
    pub hint: Option<String>,
    pub usage: Option<Usage>,
    pub duration_ms: u64,
}

/// Найти исполняемый файл агента: путь/имя из конфига или команду по умолчанию.
pub fn resolve_binary(
    provider: ProviderId,
    config: &ProviderConfig,
) -> Result<PathBuf, AgentError> {
    let adapter = adapter_for(provider);
    let configured = config
        .binary
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if configured.is_none()
        && let Some(binary) = managed_binary(provider)
    {
        return Ok(binary);
    }
    let requested = configured.unwrap_or_else(|| adapter.default_program());
    which::which(requested).map_err(|_| AgentError::NotFound {
        provider,
        reason: format!(
            "команда `{requested}` не найдена в PATH. Установите {} CLI или укажите путь в providers.{}.binary в конфиге",
            provider.title(),
            provider
        ),
    })
}

/// Проверить, установлен ли CLI и отвечает ли он на `--version`.
///
/// Авторизация не проверяется: VYNX не читает и не хранит токены. `login_hint`
/// подсказывает, какой официальной командой войти.
pub async fn probe(provider: ProviderId, config: &ProviderConfig) -> ProviderStatus {
    let adapter = adapter_for(provider);
    let requested = config
        .binary
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| adapter.default_program())
        .to_string();
    let login_hint = adapter.login_hint().to_string();

    if let Err(err) = adapter.validate_extra_args(&config.extra_args) {
        return ProviderStatus {
            provider,
            requested,
            binary: None,
            available: false,
            version: None,
            error: Some(err.to_string()),
            login_hint,
            warning: None,
        };
    }

    let binary = match resolve_binary(provider, config) {
        Ok(binary) => binary,
        Err(err) => {
            return ProviderStatus {
                provider,
                requested,
                binary: None,
                available: false,
                version: None,
                error: Some(err.to_string()),
                login_hint,
                warning: None,
            };
        }
    };

    let resolved = binary.to_string_lossy().into_owned();
    match probe_version(&binary).await {
        Ok(version) => {
            let compatibility = adapter.check_version(&version);
            let (available, error, warning) = match compatibility {
                VersionCompatibility::Supported { .. } => (true, None, None),
                VersionCompatibility::TooOld { found, minimum } => (
                    false,
                    Some(format!(
                        "версия CLI ({version}) ниже минимальной поддерживаемой {minimum}: найдено {found}, нужно не ниже {minimum}; обновите {} CLI",
                        provider.title()
                    )),
                    None,
                ),
                VersionCompatibility::Unknown { minimum } => (
                    true,
                    None,
                    Some(format!(
                        "не удалось распознать версию CLI «{version}»; совместимость не проверена (ожидается версия не ниже {minimum})"
                    )),
                ),
            };
            ProviderStatus {
                provider,
                requested,
                binary: Some(resolved),
                available,
                version: Some(version),
                error,
                login_hint,
                warning,
            }
        }
        Err(error) => ProviderStatus {
            provider,
            requested,
            binary: Some(resolved),
            available: false,
            version: None,
            error: Some(error),
            login_hint,
            warning: None,
        },
    }
}

pub(crate) async fn probe_version(binary: &Path) -> Result<String, String> {
    let future = agent_command(binary)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();

    let output = match tokio::time::timeout(PROBE_TIMEOUT, future).await {
        Ok(Ok(output)) => output,
        Ok(Err(err)) => return Err(format!("не удалось запустить: {err}")),
        Err(_) => {
            return Err(format!(
                "не ответил на --version за {} с",
                PROBE_TIMEOUT.as_secs()
            ));
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let text = if !stdout.trim().is_empty() {
        stdout
    } else {
        stderr
    };
    let cleaned = strip_ansi(&text);
    let first_line = cleaned
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| shorten(line, 200));

    if output.status.success() {
        Ok(first_line.unwrap_or_else(|| "версия не указана".to_string()))
    } else {
        let code = output
            .status
            .code()
            .map(|code| format!("код {code}"))
            .unwrap_or_else(|| "сигнал".to_string());
        match first_line {
            Some(line) => Err(format!("--version завершился с ошибкой ({code}): {line}")),
            None => Err(format!("--version завершился с ошибкой ({code})")),
        }
    }
}

/// Запустить одного агента и вернуть итог шага.
///
/// Процесс запускается напрямую, без shell: `program` + массив аргументов,
/// рабочий каталог — папка проекта. Stdout и stderr читаются одновременно,
/// события хода работы отправляются в `events`. По `cancel` процесс убивается.
pub async fn run_agent(req: AgentRunRequest) -> StepOutcome {
    let started = Instant::now();
    let adapter = adapter_for(req.provider);
    let provider = req.provider;

    let binary = match resolve_binary(provider, &req.config) {
        Ok(binary) => binary,
        Err(err) => {
            return quick_failure(
                started,
                err.to_string(),
                Some(FailureKind::CommandNotFound),
                Some(format!(
                    "Проверьте установку {} CLI и PATH или укажите путь в providers.{}.binary в настройках.",
                    provider.title(),
                    provider
                )),
            );
        }
    };

    let model = req
        .model_override
        .clone()
        .or_else(|| req.config.model.clone());

    let invocation = match adapter.build_invocation(&InvocationContext {
        project: &req.project,
        prompt: &req.prompt,
        access: req.access,
        model: model.as_deref(),
        extra_args: &req.config.extra_args,
    }) {
        Ok(invocation) => invocation,
        Err(err) => {
            let kind =
                matches!(err, AgentError::NotFound { .. }).then_some(FailureKind::CommandNotFound);
            return quick_failure(started, err.to_string(), kind, None);
        }
    };

    let program_display = binary.to_string_lossy().into_owned();
    // Job Object на Windows / отдельная группа процессов на Unix, чтобы
    // остановка завершала и внуков, которых запустил агент.
    let mut tree = ProcessTree::prepare();
    let mut command = agent_command(&binary);
    command
        .args(&invocation.args)
        .current_dir(&req.project)
        .stdin(if invocation.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    tree.configure(&mut command);
    for (key, value) in &invocation.extra_env {
        command.env(key, value);
    }

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => {
            let message =
                format!("не удалось запустить агента «{provider}» ({program_display}): {err}");
            write_log_stub(&req.log_dir, &message);
            let kind = (err.kind() == std::io::ErrorKind::NotFound)
                .then_some(FailureKind::CommandNotFound);
            return quick_failure(started, message, kind, None);
        }
    };
    tree.attach(&child);

    // --- stdout: потоковый разбор строк ---
    let stdout_pipe = child.stdout.take().expect("stdout должен быть piped");
    let stdout_events = req.events.clone();
    let stdout_task = tokio::spawn(async move {
        let mut reader = BufReader::new(stdout_pipe);
        let mut parser = adapter.output_parser();
        let mut buffer: Vec<u8> = Vec::new();
        let mut raw = String::new();
        let mut truncated = false;
        loop {
            buffer.clear();
            // Bound allocations even if the agent never emits a newline.
            let limit = MAX_CAPTURE_BYTES.saturating_sub(raw.len()) + 1;
            match (&mut reader)
                .take(limit as u64)
                .read_until(b'\n', &mut buffer)
                .await
            {
                Ok(0) => break,
                Ok(size) if size >= limit => {
                    truncated = true;
                    let _ = tokio::io::copy(&mut reader, &mut tokio::io::sink()).await;
                    break;
                }
                Ok(_) => {}
                Err(_) => {
                    truncated = true;
                    break;
                }
            }
            let line_bytes = buffer.strip_suffix(b"\n").unwrap_or(buffer.as_slice());
            let line_bytes = line_bytes.strip_suffix(b"\r").unwrap_or(line_bytes);
            let line = String::from_utf8_lossy(line_bytes);
            if !truncated {
                if raw.len().saturating_add(line.len()).saturating_add(1) <= MAX_CAPTURE_BYTES {
                    raw.push_str(&line);
                    raw.push('\n');
                } else {
                    truncated = true;
                }
            }
            for event in parser.feed_line(&line) {
                send_event(&stdout_events, RunEvent::Agent { provider, event });
            }
        }
        (parser, raw, truncated)
    });

    // --- stderr: строки для прогресса и полный лог ---
    let stderr_pipe = child.stderr.take().expect("stderr должен быть piped");
    let stderr_events = req.events.clone();
    let stderr_task = tokio::spawn(async move {
        let mut reader = BufReader::new(stderr_pipe);
        let mut buffer: Vec<u8> = Vec::new();
        let mut raw = String::new();
        let mut truncated = false;
        loop {
            buffer.clear();
            // Bound allocations even if the agent never emits a newline.
            let limit = MAX_CAPTURE_BYTES.saturating_sub(raw.len()) + 1;
            match (&mut reader)
                .take(limit as u64)
                .read_until(b'\n', &mut buffer)
                .await
            {
                Ok(0) => break,
                Ok(size) if size >= limit => {
                    truncated = true;
                    let _ = tokio::io::copy(&mut reader, &mut tokio::io::sink()).await;
                    break;
                }
                Ok(_) => {}
                Err(_) => {
                    truncated = true;
                    break;
                }
            }
            let line_bytes = buffer.strip_suffix(b"\n").unwrap_or(buffer.as_slice());
            let line_bytes = line_bytes.strip_suffix(b"\r").unwrap_or(line_bytes);
            let line = String::from_utf8_lossy(line_bytes);
            if !truncated {
                if raw.len().saturating_add(line.len()).saturating_add(1) <= MAX_CAPTURE_BYTES {
                    raw.push_str(&line);
                    raw.push('\n');
                } else {
                    truncated = true;
                }
            }
            if !strip_ansi(&line).trim().is_empty() {
                send_event(
                    &stderr_events,
                    RunEvent::Stderr {
                        provider,
                        line: line.into_owned(),
                    },
                );
            }
        }
        (raw, truncated)
    });

    // --- stdin: текст задания, затем закрытие потока ---
    let stdin_task = match invocation.stdin {
        Some(text) => {
            let mut stdin = child.stdin.take().expect("stdin должен быть piped");
            Some(tokio::spawn(async move {
                let _ = stdin.write_all(text.as_bytes()).await;
                let _ = stdin.shutdown().await;
            }))
        }
        None => {
            drop(child.stdin.take());
            None
        }
    };

    // --- ожидание процесса: остановка, таймаут, выход ---
    let timeout_secs = req.timeout_secs.max(1);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
    let timeout_sleep = tokio::time::sleep_until(deadline);
    tokio::pin!(timeout_sleep);
    let mut timed_out = false;
    let mut cancel = req.cancel.clone();
    let mut cancelled = *cancel.borrow();
    if cancelled {
        tree.kill(&mut child);
    }
    let mut cancel_open = true;
    let mut wait_error: Option<String> = None;
    let mut exit_code: Option<i32> = None;

    loop {
        if !cancelled && !timed_out && *cancel.borrow() {
            cancelled = true;
            tree.kill(&mut child);
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_code = status.code();
                break;
            }
            Ok(None) => {}
            Err(err) => {
                wait_error = Some(format!("не удалось дождаться завершения агента: {err}"));
                tree.kill(&mut child);
                break;
            }
        }
        tokio::select! {
            changed = cancel.changed(), if cancel_open && !cancelled && !timed_out => {
                match changed {
                    Ok(()) => {
                        if *cancel.borrow() {
                            cancelled = true;
                            tree.kill(&mut child);
                        }
                    }
                    Err(_) => { cancel_open = false; }
                }
            }
            _ = &mut timeout_sleep, if !timed_out => {
                timed_out = true;
                // Завершаем всё дерево: и агента, и запущенных им потомков.
                tree.kill(&mut child);
            }
            _ = tokio::time::sleep(Duration::from_millis(20)) => {}
        }
    }
    drop(child);
    // Если агент оставил фоновых потомков, они не должны держать pipes
    // (в том числе после таймаута или отмены).
    tree.kill_remaining();

    // --- дождаться чтения потоков ---
    let stdout_result = tokio::time::timeout(PIPE_DRAIN_TIMEOUT, stdout_task).await;
    let stderr_result = tokio::time::timeout(PIPE_DRAIN_TIMEOUT, stderr_task).await;
    if let Some(task) = stdin_task {
        let mut task = task;
        if tokio::time::timeout(PIPE_DRAIN_TIMEOUT, &mut task)
            .await
            .is_err()
        {
            task.abort();
        }
    }

    let (parser, stdout_raw, stdout_truncated) = match stdout_result {
        Ok(Ok(value)) => value,
        _ => {
            let message = "не удалось дочитать вывод агента после завершения процесса".to_string();
            write_log_stub(&req.log_dir, &message);
            return quick_failure(started, message, None, None);
        }
    };
    let (stderr_raw, stderr_truncated) = match stderr_result {
        Ok(Ok(value)) => value,
        _ => (String::new(), false),
    };

    write_logs(
        &req.log_dir,
        &stdout_raw,
        stdout_truncated,
        &stderr_raw,
        stderr_truncated,
    );

    let parsed = parser.finish(exit_code, &stdout_raw);
    let stderr_clean = strip_ansi(&stderr_raw);
    let last_stderr_line = last_non_empty_line(&stderr_clean);

    let mut final_response: Option<String> = None;
    let mut error: Option<String> = None;
    let status;

    let mut invalid_response = false;

    if cancelled {
        status = RunStatus::Cancelled;
    } else if timed_out {
        status = RunStatus::Failed;
        error = Some(format!(
            "агент остановлен по таймауту: превышен лимит времени выполнения {timeout_secs} с"
        ));
    } else if let Some(message) = wait_error {
        status = RunStatus::Failed;
        error = Some(message);
    } else if let Some(message) = parsed.error {
        status = RunStatus::Failed;
        error = Some(message);
    } else if exit_code != Some(0) {
        status = RunStatus::Failed;
        let base = match exit_code {
            Some(code) => format!("агент завершился с кодом {code}"),
            None => "агент завершился аварийно (без кода выхода)".to_string(),
        };
        error = Some(match &last_stderr_line {
            Some(line) => format!("{base}: {}", shorten(line, 300)),
            None => base,
        });
    } else if stdout_truncated {
        status = RunStatus::Failed;
        invalid_response = true;
        error = Some("Вывод агента неполный или превышает лимит 16 МиБ".into());
    } else if !req.plain_text && parsed.invalid.is_some() {
        // Строгий режим: битый JSON, неожиданный формат или отсутствие
        // обязательного поля ответа не принимаются за итог шага.
        status = RunStatus::Failed;
        error = parsed.invalid.clone();
        invalid_response = true;
    } else if let Some(text) = parsed.final_text.clone() {
        status = RunStatus::Succeeded;
        final_response = Some(text);
    } else if req.plain_text {
        // Явный режим совместимости: структурированного ответа нет —
        // используем stdout как обычный текст.
        match clean_text(&stdout_raw) {
            Some(text) => {
                status = RunStatus::Succeeded;
                final_response = Some(text);
            }
            None => {
                status = RunStatus::Failed;
                error = Some("агент завершился без вывода".to_string());
                invalid_response = true;
            }
        }
    } else if parsed.saw_structured {
        status = RunStatus::Failed;
        error =
            Some("структурированный вывод CLI не содержал итогового текстового ответа".to_string());
        invalid_response = true;
    } else if stdout_raw.trim().is_empty() {
        status = RunStatus::Failed;
        error = Some("агент завершился без вывода".to_string());
        invalid_response = true;
    } else {
        status = RunStatus::Failed;
        error = Some(
            "агент вывел обычный текст вместо структурированного ответа; строгий режим VYNX не принимает такой вывод за итог".to_string(),
        );
        invalid_response = true;
    }

    let mut failure_kind = None;
    let mut hint = None;
    if status == RunStatus::Failed {
        if timed_out {
            failure_kind = Some(FailureKind::Timeout);
            hint = Some(format!(
                "Агент не уложился в отведённое время ({timeout_secs} с) и был остановлен. Увеличьте лимит через --timeout или providers.{provider}.timeout_secs, либо упростите задачу."
            ));
        } else if invalid_response {
            failure_kind = Some(FailureKind::InvalidResponse);
            hint = Some(format!(
                "Проверьте версию {} CLI (`vynx doctor`) и при необходимости обновите агента. Если CLI штатно выводит обычный текст, включите режим совместимости: --plain-text или providers.{provider}.plain_text = true.",
                provider.title()
            ));
        } else {
            let combined = format!("{}\n{}", error.clone().unwrap_or_default(), stderr_raw);
            if let Some((kind, text)) = classify_failure(&combined) {
                failure_kind = Some(kind);
                hint = Some(match kind {
                    FailureKind::Auth => format!("{text} {}", adapter.login_hint()),
                    _ => text.to_string(),
                });
            }
        }
    }

    StepOutcome {
        status,
        exit_code,
        final_response,
        error,
        failure_kind,
        hint,
        usage: parsed.usage,
        duration_ms: started.elapsed().as_millis() as u64,
    }
}

fn quick_failure(
    started: Instant,
    message: String,
    failure_kind: Option<FailureKind>,
    hint: Option<String>,
) -> StepOutcome {
    StepOutcome {
        status: RunStatus::Failed,
        exit_code: None,
        final_response: None,
        error: Some(message),
        failure_kind,
        hint,
        usage: None,
        duration_ms: started.elapsed().as_millis() as u64,
    }
}

fn send_event(events: &Option<mpsc::UnboundedSender<RunEvent>>, event: RunEvent) {
    if let Some(sender) = events {
        let _ = sender.send(event);
    }
}

fn last_non_empty_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .map(str::to_string)
}

fn stdout_log_text(raw: &str, truncated: bool) -> String {
    let mut text = raw.to_string();
    if truncated {
        text.push_str(&format!(
            "\n[VYNX] вывод обрезан: превышен лимит {} МиБ\n",
            MAX_CAPTURE_BYTES / (1024 * 1024)
        ));
    }
    text
}

fn write_logs(
    dir: &Path,
    stdout_raw: &str,
    stdout_truncated: bool,
    stderr_raw: &str,
    stderr_truncated: bool,
) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(
        dir.join("stdout.log"),
        stdout_log_text(&vynx_core::store::redact(stdout_raw), stdout_truncated),
    );
    let _ = std::fs::write(
        dir.join("stderr.log"),
        stdout_log_text(&vynx_core::store::redact(stderr_raw), stderr_truncated),
    );
}

fn write_log_stub(dir: &Path, message: &str) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(dir.join("stdout.log"), "");
    let _ = std::fs::write(dir.join("stderr.log"), format!("[VYNX] {message}\n"));
}
