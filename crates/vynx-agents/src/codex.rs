use serde_json::Value;
use vynx_core::{AccessMode, ProviderId, Usage};

use crate::adapter::{
    AgentAdapter, AgentError, Invocation, InvocationContext, reject_access_flags,
};
use crate::parser::{
    AgentEvent, OutputParser, ParseOutcome, clean_text, extract_error, json_u64, parse_json_line,
    shorten,
};

/// Адаптер OpenAI Codex CLI.
///
/// Запуск: `codex exec --json --skip-git-repo-check --sandbox <режим> [--model <м>] -`
/// Промпт передаётся через stdin (аргумент `-`), чтобы текст задачи не мог
/// выглядеть как флаг. Ответ читается из JSONL-событий `item.completed`
/// с типом `agent_message`.
pub struct CodexAdapter;

/// Флаги Codex, которые меняют песочницу, политику подтверждений,
/// профиль/конфиг, рабочий каталог или набор доступных каталогов.
const CODEX_ACCESS_LONG_FLAGS: &[&str] = &[
    "--sandbox",
    "--dangerously-bypass-approvals-and-sandbox",
    "--full-auto",
    "--ask-for-approval",
    "--config",
    "--profile",
    "--yolo",
    "--cd",
    "--add-dir",
];
const CODEX_ACCESS_SHORT_FLAGS: &[&str] = &["-s", "-a", "-c", "-p", "-C"];

impl AgentAdapter for CodexAdapter {
    fn provider(&self) -> ProviderId {
        ProviderId::Codex
    }

    fn default_program(&self) -> &'static str {
        "codex"
    }

    fn login_hint(&self) -> &'static str {
        "выполните `codex login` в терминале и войдите через ChatGPT"
    }

    fn validate_extra_args(&self, extra_args: &[String]) -> Result<(), AgentError> {
        reject_access_flags(
            ProviderId::Codex,
            extra_args,
            CODEX_ACCESS_LONG_FLAGS,
            CODEX_ACCESS_SHORT_FLAGS,
        )
    }

    fn build_invocation(&self, ctx: &InvocationContext<'_>) -> Result<Invocation, AgentError> {
        self.validate_extra_args(ctx.extra_args)?;
        let mut args: Vec<String> = vec![
            "exec".into(),
            "--json".into(),
            "--skip-git-repo-check".into(),
            "--sandbox".into(),
            sandbox_for(ctx.access).into(),
        ];
        if let Some(model) = ctx.model.map(str::trim).filter(|model| !model.is_empty()) {
            args.push("--model".into());
            args.push(model.to_string());
        }
        // Дополнительные аргументы из конфига идут после наших флагов,
        // но до `-`, чтобы промпт всегда оставался последним.
        args.extend(ctx.extra_args.iter().cloned());
        args.push("-".into());

        Ok(Invocation {
            args,
            stdin: Some(ctx.prompt.to_string()),
            extra_env: Vec::new(),
        })
    }

    fn output_parser(&self) -> Box<dyn OutputParser> {
        Box::new(CodexParser::default())
    }
}

/// Режим песочницы Codex для режима доступа VYNX.
///
/// `codex exec` по умолчанию работает в read-only; для изменений нужно явно
/// разрешить `workspace-write` или `danger-full-access`.
pub fn sandbox_for(access: AccessMode) -> &'static str {
    match access {
        AccessMode::ReadOnly => "read-only",
        AccessMode::WorkspaceWrite => "workspace-write",
        AccessMode::FullAccess => "danger-full-access",
    }
}

#[derive(Debug, Default)]
pub struct CodexParser {
    messages: Vec<String>,
    /// Фатальная ошибка из `turn.failed`.
    fatal_error: Option<String>,
    /// Ошибка из события `error`; считается итоговой, только если ответа нет.
    soft_error: Option<String>,
    usage: Option<Usage>,
    saw_structured: bool,
    /// Битые JSON-строки или неожиданный формат строки протокола.
    invalid: Option<String>,
}

#[cfg(test)]
impl CodexParser {
    fn finish_outcome(self, exit_code: Option<i32>, stdout_raw: &str) -> ParseOutcome {
        OutputParser::finish(Box::new(self), exit_code, stdout_raw)
    }
}

impl OutputParser for CodexParser {
    fn feed_line(&mut self, line: &str) -> Vec<AgentEvent> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        let Some(value) = parse_json_line(trimmed) else {
            // Строки логов не начинаются с JSON-скобок и игнорируются, но
            // битый JSON — признак некорректного протокола/версии CLI.
            if trimmed.starts_with('{') || trimmed.starts_with('[') {
                self.invalid.get_or_insert_with(|| {
                    format!(
                        "некорректная JSON-строка в выводе Codex: {}",
                        shorten(trimmed, 120)
                    )
                });
            }
            return Vec::new();
        };
        self.saw_structured = true;
        let mut events = Vec::new();
        let event_type = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();

        match event_type {
            "item.started" | "item.completed" => {
                let Some(item) = value.get("item") else {
                    return events;
                };
                let completed = event_type == "item.completed";
                let item_type = item.get("type").and_then(Value::as_str).unwrap_or_default();
                match item_type {
                    "agent_message" if completed => {
                        if let Some(text) = item
                            .get("text")
                            .and_then(Value::as_str)
                            .and_then(clean_text)
                        {
                            self.messages.push(text);
                        }
                    }
                    "command_execution" => {
                        let command = item
                            .get("command")
                            .and_then(Value::as_str)
                            .map(|command| shorten(command, 160));
                        if let Some(command) = command {
                            if completed {
                                let exit_code = item.get("exit_code").and_then(Value::as_i64);
                                let suffix = match exit_code {
                                    Some(0) | None => String::new(),
                                    Some(code) => format!(" (код {code})"),
                                };
                                events.push(AgentEvent::progress(format!(
                                    "команда завершена: {command}{suffix}"
                                )));
                            } else {
                                events.push(AgentEvent::progress(format!("команда: {command}")));
                            }
                        }
                    }
                    "file_change" if completed => {
                        let paths: Vec<String> = item
                            .get("changes")
                            .and_then(Value::as_array)
                            .map(|changes| {
                                changes
                                    .iter()
                                    .filter_map(|change| {
                                        change
                                            .get("path")
                                            .and_then(Value::as_str)
                                            .map(str::to_string)
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        if paths.is_empty() {
                            events.push(AgentEvent::progress("файлы изменены"));
                        } else {
                            events.push(AgentEvent::progress(format!(
                                "изменены файлы: {}",
                                shorten(&paths.join(", "), 200)
                            )));
                        }
                    }
                    "mcp_tool_call" => {
                        let server = item.get("server").and_then(Value::as_str).unwrap_or("mcp");
                        let tool = item.get("tool").and_then(Value::as_str).unwrap_or("вызов");
                        let verb = if completed {
                            "завершён"
                        } else {
                            "выполняется"
                        };
                        events.push(AgentEvent::progress(format!("MCP {server}.{tool} {verb}")));
                    }
                    _ => {}
                }
            }
            "turn.completed" => {
                if let Some(usage) = value.get("usage").and_then(codex_usage) {
                    self.usage = Some(usage);
                }
            }
            "turn.failed" => {
                let message = value
                    .get("error")
                    .and_then(extract_error)
                    .or_else(|| {
                        value
                            .get("message")
                            .and_then(Value::as_str)
                            .and_then(clean_text)
                    })
                    .unwrap_or_else(|| "ход завершился ошибкой".to_string());
                events.push(AgentEvent::error(message.clone()));
                self.fatal_error = Some(message);
            }
            "error" => {
                let message = value
                    .get("error")
                    .and_then(extract_error)
                    .or_else(|| {
                        value
                            .get("message")
                            .and_then(Value::as_str)
                            .and_then(clean_text)
                    })
                    .unwrap_or_else(|| "ошибка агента".to_string());
                events.push(AgentEvent::error(message.clone()));
                if self.soft_error.is_none() {
                    self.soft_error = Some(message);
                }
            }
            // thread.started, turn.started и незнакомые события не показываем.
            _ => {}
        }

        events
    }

    fn finish(self: Box<Self>, _exit_code: Option<i32>, _stdout_raw: &str) -> ParseOutcome {
        let final_text = self.messages.last().cloned();
        let error = match self.fatal_error {
            Some(error) => Some(error),
            None if final_text.is_none() => self.soft_error,
            None => None,
        };
        let invalid = self.invalid.or_else(|| {
            (self.saw_structured && error.is_none() && final_text.is_none()).then(|| {
                "в JSONL-выводе Codex нет итогового ответа (item.completed с item.type = agent_message)"
                    .to_string()
            })
        });
        ParseOutcome {
            final_text,
            error,
            usage: self.usage,
            saw_structured: self.saw_structured,
            invalid,
        }
    }
}

fn codex_usage(usage: &Value) -> Option<Usage> {
    let input_tokens = usage.get("input_tokens").and_then(json_u64);
    let output_tokens = usage.get("output_tokens").and_then(json_u64);
    let cached_input_tokens = usage.get("cached_input_tokens").and_then(json_u64);
    let total_tokens = match (input_tokens, output_tokens) {
        (Some(input), Some(output)) => Some(input.saturating_add(output)),
        _ => usage.get("total_tokens").and_then(json_u64),
    };
    Usage {
        input_tokens,
        output_tokens,
        total_tokens,
        cached_input_tokens,
        cost_usd: None,
    }
    .into_option()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_json_line;

    fn invocation(
        access: AccessMode,
        model: Option<&str>,
        extra: &[String],
        prompt: &str,
    ) -> Invocation {
        CodexAdapter
            .build_invocation(&InvocationContext {
                project: std::path::Path::new("."),
                prompt,
                access,
                model,
                extra_args: extra,
            })
            .unwrap()
    }

    #[test]
    fn builds_non_interactive_command_with_prompt_on_stdin() {
        let inv = invocation(
            AccessMode::WorkspaceWrite,
            Some("gpt-5-codex"),
            &[],
            "сделай задачу",
        );
        assert_eq!(
            inv.args,
            [
                "exec",
                "--json",
                "--skip-git-repo-check",
                "--sandbox",
                "workspace-write",
                "--model",
                "gpt-5-codex",
                "-"
            ]
        );
        assert_eq!(inv.stdin.as_deref(), Some("сделай задачу"));
    }

    #[test]
    fn access_modes_map_to_codex_sandboxes() {
        assert_eq!(sandbox_for(AccessMode::ReadOnly), "read-only");
        assert_eq!(sandbox_for(AccessMode::WorkspaceWrite), "workspace-write");
        assert_eq!(sandbox_for(AccessMode::FullAccess), "danger-full-access");
    }

    #[test]
    fn prompt_is_never_placed_in_args() {
        let evil = "--dangerously-bypass-approvals-and-sandbox";
        let inv = invocation(AccessMode::ReadOnly, None, &[], evil);
        assert!(!inv.args.iter().any(|arg| arg == evil));
        assert_eq!(inv.stdin.as_deref(), Some(evil));
        assert_eq!(inv.args.last().map(String::as_str), Some("-"));
    }

    #[test]
    fn extra_args_go_before_stdin_marker() {
        let extra = vec![
            "--ephemeral".to_string(),
            "--color".to_string(),
            "never".to_string(),
        ];
        let inv = invocation(AccessMode::ReadOnly, None, &extra, "задача");
        let position = inv
            .args
            .iter()
            .position(|arg| arg == "--ephemeral")
            .unwrap();
        assert!(position < inv.args.len() - 1);
        assert_eq!(inv.args.last().map(String::as_str), Some("-"));
    }

    #[test]
    fn parses_jsonl_messages_progress_and_usage() {
        let lines = [
            r#"{"type":"thread.started","thread_id":"t1"}"#,
            r#"{"type":"turn.started"}"#,
            r#"{"type":"item.started","item":{"id":"i1","type":"command_execution","command":"cargo test","status":"in_progress"}}"#,
            r#"{"type":"item.completed","item":{"id":"i1","type":"command_execution","command":"cargo test","exit_code":0,"status":"completed"}}"#,
            r#"{"type":"item.completed","item":{"id":"i2","type":"file_change","changes":[{"path":"src/main.rs","kind":"update"}],"status":"completed"}}"#,
            r#"{"type":"item.completed","item":{"id":"i3","type":"agent_message","text":"Готово: тесты проходят."}}"#,
            r#"{"type":"turn.completed","usage":{"input_tokens":1200,"cached_input_tokens":200,"output_tokens":80}}"#,
        ];
        let mut parser = CodexParser::default();
        let mut events = Vec::new();
        for line in lines {
            events.extend(parser.feed_line(line));
        }
        let outcome = parser.finish_outcome(Some(0), "");
        assert_eq!(
            outcome.final_text.as_deref(),
            Some("Готово: тесты проходят.")
        );
        assert!(outcome.error.is_none());
        assert!(outcome.saw_structured);
        let usage = outcome.usage.unwrap();
        assert_eq!(usage.input_tokens, Some(1200));
        assert_eq!(usage.output_tokens, Some(80));
        assert_eq!(usage.total_tokens, Some(1280));
        assert_eq!(usage.cached_input_tokens, Some(200));

        let progress: Vec<String> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::Progress { message } => Some(message.clone()),
                _ => None,
            })
            .collect();
        assert!(progress.contains(&"команда: cargo test".to_string()));
        assert!(progress.contains(&"команда завершена: cargo test".to_string()));
        assert!(progress.iter().any(|line| line.contains("src/main.rs")));
    }

    #[test]
    fn last_agent_message_wins() {
        let mut parser = CodexParser::default();
        parser.feed_line(
            r#"{"type":"item.completed","item":{"type":"agent_message","text":"первое"}}"#,
        );
        parser.feed_line(
            r#"{"type":"item.completed","item":{"type":"agent_message","text":"второе"}}"#,
        );
        let outcome = parser.finish_outcome(Some(0), "");
        assert_eq!(outcome.final_text.as_deref(), Some("второе"));
    }

    #[test]
    fn turn_failed_is_fatal_even_with_partial_message() {
        let mut parser = CodexParser::default();
        parser.feed_line(
            r#"{"type":"item.completed","item":{"type":"agent_message","text":"частичный ответ"}}"#,
        );
        parser.feed_line(r#"{"type":"turn.failed","error":{"message":"usage limit reached"}}"#);
        let outcome = parser.finish_outcome(Some(1), "");
        assert_eq!(outcome.error.as_deref(), Some("usage limit reached"));
        assert_eq!(outcome.final_text.as_deref(), Some("частичный ответ"));
    }

    #[test]
    fn soft_error_without_answer_becomes_error() {
        let mut parser = CodexParser::default();
        parser.feed_line(r#"{"type":"error","message":"stream disconnected"}"#);
        let outcome = parser.finish_outcome(Some(0), "");
        assert_eq!(outcome.error.as_deref(), Some("stream disconnected"));
        assert!(outcome.final_text.is_none());

        let mut parser = CodexParser::default();
        parser.feed_line(r#"{"type":"error","message":"transient"}"#);
        parser.feed_line(
            r#"{"type":"item.completed","item":{"type":"agent_message","text":"ответ"}}"#,
        );
        let outcome = parser.finish_outcome(Some(0), "");
        assert!(outcome.error.is_none());
        assert_eq!(outcome.final_text.as_deref(), Some("ответ"));
        assert!(parse_json_line(r#"{"type":"error"}"#).is_some());
    }

    #[test]
    fn extra_args_cannot_override_sandbox_or_approval_policy() {
        let forbidden: &[&[&str]] = &[
            &["--sandbox", "danger-full-access"],
            &["--sandbox=danger-full-access"],
            &["-s", "danger-full-access"],
            &["-sdanger-full-access"],
            &["--dangerously-bypass-approvals-and-sandbox"],
            &["--full-auto"],
            &["-c", "sandbox_mode=\"danger-full-access\""],
            &["--config=sandbox_mode=\"danger-full-access\""],
            &["--profile", "unsafe"],
            &["-punsafe"],
            &["--ask-for-approval", "never"],
            &["-a", "never"],
            &["--cd", "/tmp"],
            &["-C", "/tmp"],
            &["--add-dir", "/tmp"],
        ];
        for args in forbidden {
            let extra: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
            let err = CodexAdapter
                .validate_extra_args(&extra)
                .unwrap_err()
                .to_string();
            assert!(err.contains("режим доступа"), "{args:?}: {err}");
            assert!(err.contains("extra_args"), "{args:?}: {err}");
            // Даже read-only не позволяет собрать команду с опасным флагом.
            let result = CodexAdapter.build_invocation(&InvocationContext {
                project: std::path::Path::new("."),
                prompt: "задача",
                access: AccessMode::ReadOnly,
                model: None,
                extra_args: &extra,
            });
            assert!(result.is_err(), "{args:?}");
        }

        let allowed: Vec<String> = ["--color", "never", "--ephemeral"]
            .into_iter()
            .map(str::to_string)
            .collect();
        assert!(CodexAdapter.validate_extra_args(&allowed).is_ok());
        let inv = invocation(AccessMode::ReadOnly, None, &allowed, "задача");
        assert!(inv.args.contains(&"--ephemeral".to_string()));
        assert!(inv.args.contains(&"never".to_string()));
    }

    #[test]
    fn non_json_output_sets_saw_structured_false() {
        let mut parser = CodexParser::default();
        let events = parser.feed_line("просто текст от старой версии CLI");
        assert!(events.is_empty());
        let outcome = parser.finish_outcome(Some(0), "просто текст");
        assert!(!outcome.saw_structured);
        assert!(outcome.final_text.is_none());
        // Обычный текст — не битый JSON: решение принимает строгий режим раннера.
        assert!(outcome.invalid.is_none());
    }

    #[test]
    fn malformed_json_line_marks_response_invalid() {
        let mut parser = CodexParser::default();
        assert!(
            parser
                .feed_line(r#"{"type":"item.completed","broken":"#)
                .is_empty()
        );
        let outcome = parser.finish_outcome(Some(0), "");
        assert!(!outcome.saw_structured);
        let invalid = outcome.invalid.expect("битый JSON должен пометить ответ");
        assert!(invalid.contains("некорректная JSON-строка"), "{invalid}");
        assert!(invalid.contains("Codex"), "{invalid}");
    }

    #[test]
    fn structured_output_without_answer_is_invalid() {
        let mut parser = CodexParser::default();
        parser.feed_line(r#"{"type":"thread.started","thread_id":"t1"}"#);
        parser
            .feed_line(r#"{"type":"turn.completed","usage":{"input_tokens":5,"output_tokens":0}}"#);
        let outcome = parser.finish_outcome(Some(0), "");
        assert!(outcome.saw_structured);
        assert!(outcome.final_text.is_none());
        let invalid = outcome.invalid.expect("нет agent_message — ответ неполный");
        assert!(invalid.contains("agent_message"), "{invalid}");
    }

    #[test]
    fn malformed_line_after_answer_still_marks_response_invalid() {
        let mut parser = CodexParser::default();
        parser.feed_line(
            r#"{"type":"item.completed","item":{"type":"agent_message","text":"ответ"}}"#,
        );
        parser.feed_line("{not json");
        let outcome = parser.finish_outcome(Some(0), "");
        assert_eq!(outcome.final_text.as_deref(), Some("ответ"));
        assert!(outcome.invalid.is_some());
    }

    #[test]
    fn valid_structured_output_is_not_invalid() {
        let mut parser = CodexParser::default();
        parser.feed_line(
            r#"{"type":"item.completed","item":{"type":"agent_message","text":"ответ"}}"#,
        );
        let outcome = parser.finish_outcome(Some(0), "");
        assert_eq!(outcome.final_text.as_deref(), Some("ответ"));
        assert!(outcome.invalid.is_none());
    }
}
