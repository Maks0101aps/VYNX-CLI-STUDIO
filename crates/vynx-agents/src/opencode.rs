use serde_json::Value;
use vynx_core::{AccessMode, ProviderId, Usage};

use crate::adapter::{
    AgentAdapter, AgentError, Invocation, InvocationContext, reject_access_flags,
};
use crate::parser::{
    AgentEvent, OutputParser, ParseOutcome, add_opt, clean_text, extract_error, json_u64,
    parse_json_line, shorten,
};

/// Флаги OpenCode, которые меняют агента или включают авто-подтверждения.
const OPENCODE_ACCESS_LONG_FLAGS: &[&str] =
    &["--agent", "--auto", "--dangerously-skip-permissions"];

/// Адаптер OpenCode CLI.
///
/// Запуск: `opencode run --format json [--agent plan | --auto] [--model <м>] [extra] -- <задача>`
///
/// * `read-only` — встроенный агент `plan` (не меняет файлы);
/// * `workspace-write` — обычный агент OpenCode без авто-подтверждений:
///   действия, требующие разрешения, в headless-режиме не подтверждаются;
/// * `full-access` — флаг `--auto`, авто-подтверждение разрешений.
///
/// Промпт идёт после `--`, поэтому не может быть принят за флаг.
pub struct OpenCodeAdapter;

impl AgentAdapter for OpenCodeAdapter {
    fn provider(&self) -> ProviderId {
        ProviderId::Opencode
    }

    fn default_program(&self) -> &'static str {
        "opencode"
    }

    fn login_hint(&self) -> &'static str {
        "выполните `opencode auth login` и выберите провайдера и способ входа"
    }

    fn validate_extra_args(&self, extra_args: &[String]) -> Result<(), AgentError> {
        reject_access_flags(
            ProviderId::Opencode,
            extra_args,
            OPENCODE_ACCESS_LONG_FLAGS,
            &[],
        )
    }

    fn build_invocation(&self, ctx: &InvocationContext<'_>) -> Result<Invocation, AgentError> {
        self.validate_extra_args(ctx.extra_args)?;
        let mut args: Vec<String> = vec!["run".into(), "--format".into(), "json".into()];
        match ctx.access {
            AccessMode::ReadOnly => {
                args.push("--agent".into());
                args.push("plan".into());
            }
            AccessMode::WorkspaceWrite => {}
            AccessMode::FullAccess => {
                args.push("--auto".into());
            }
        }
        if let Some(model) = ctx.model.map(str::trim).filter(|model| !model.is_empty()) {
            args.push("--model".into());
            args.push(model.to_string());
        }
        args.extend(ctx.extra_args.iter().cloned());
        args.push("--".into());
        args.push(ctx.prompt.to_string());

        Ok(Invocation {
            args,
            stdin: None,
            extra_env: Vec::new(),
        })
    }

    fn output_parser(&self) -> Box<dyn OutputParser> {
        Box::new(OpenCodeParser::default())
    }
}

#[derive(Debug, Default)]
struct UsageAccumulator {
    input: Option<u64>,
    output: Option<u64>,
    cached: Option<u64>,
    cost: Option<f64>,
}

impl UsageAccumulator {
    fn add_step(&mut self, tokens: Option<&Value>, cost: Option<f64>) {
        if let Some(tokens) = tokens {
            add_opt(&mut self.input, tokens.get("input").and_then(json_u64));
            add_opt(&mut self.output, tokens.get("output").and_then(json_u64));
            add_opt(
                &mut self.cached,
                tokens
                    .get("cache")
                    .and_then(|cache| cache.get("read"))
                    .and_then(json_u64)
                    .or_else(|| tokens.get("cached").and_then(json_u64)),
            );
        }
        if let Some(cost) = cost.filter(|cost| cost.is_finite()) {
            self.cost = Some(self.cost.unwrap_or(0.0) + cost);
        }
    }

    fn into_usage(self) -> Option<Usage> {
        let total = match (self.input, self.output) {
            (Some(input), Some(output)) => Some(input.saturating_add(output)),
            _ => None,
        };
        Usage {
            input_tokens: self.input,
            output_tokens: self.output,
            total_tokens: total,
            cached_input_tokens: self.cached,
            cost_usd: self.cost,
        }
        .into_option()
    }
}

/// Разбор JSONL-потока `opencode run --format=json`.
///
/// Основные события: `text` (части итогового текста в `part.text`),
/// `tool_use` (`part.tool`, `part.state.status`), `step_finish`
/// (`part.tokens`, `part.cost`), `error`.
#[derive(Debug, Default)]
pub struct OpenCodeParser {
    texts: Vec<String>,
    fatal_error: Option<String>,
    soft_error: Option<String>,
    usage: UsageAccumulator,
    saw_structured: bool,
    /// Битые JSON-строки или неожиданный формат строки протокола.
    invalid: Option<String>,
}

#[cfg(test)]
impl OpenCodeParser {
    fn finish_outcome(self, exit_code: Option<i32>, stdout_raw: &str) -> ParseOutcome {
        OutputParser::finish(Box::new(self), exit_code, stdout_raw)
    }
}

impl OutputParser for OpenCodeParser {
    fn feed_line(&mut self, line: &str) -> Vec<AgentEvent> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        let Some(value) = parse_json_line(trimmed) else {
            // Строки логов игнорируются, а битый JSON — признак проблемы
            // протокола или несовместимой версии CLI.
            if trimmed.starts_with('{') || trimmed.starts_with('[') {
                self.invalid.get_or_insert_with(|| {
                    format!(
                        "некорректная JSON-строка в выводе OpenCode: {}",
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
            "text" => {
                let text = value
                    .pointer("/part/text")
                    .and_then(Value::as_str)
                    .or_else(|| value.get("text").and_then(Value::as_str))
                    .and_then(clean_text);
                if let Some(text) = text
                    && self.texts.last() != Some(&text)
                {
                    self.texts.push(text);
                }
            }
            "tool_use" => {
                let tool = value
                    .pointer("/part/tool")
                    .and_then(Value::as_str)
                    .or_else(|| value.pointer("/part/name").and_then(Value::as_str));
                let status = value
                    .pointer("/part/state/status")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if let Some(tool) = tool {
                    match status {
                        "pending" | "running" => {
                            events.push(AgentEvent::progress(format!("инструмент: {tool}")));
                        }
                        "error" => {
                            let detail = value
                                .pointer("/part/state/error")
                                .and_then(Value::as_str)
                                .map(|detail| shorten(detail, 160));
                            let message = match detail {
                                Some(detail) => format!("инструмент {tool}: ошибка — {detail}"),
                                None => format!("инструмент {tool}: ошибка"),
                            };
                            events.push(AgentEvent::progress(message));
                        }
                        _ => {}
                    }
                }
            }
            "step_finish" => {
                let part = value.get("part");
                let tokens = part.and_then(|part| part.get("tokens"));
                let cost = part
                    .and_then(|part| part.get("cost"))
                    .and_then(Value::as_f64);
                self.usage.add_step(tokens, cost);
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
                self.fatal_error = Some(message);
            }
            // step_start, reasoning и незнакомые события не показываем.
            _ => {}
        }

        events
    }

    fn finish(self: Box<Self>, _exit_code: Option<i32>, _stdout_raw: &str) -> ParseOutcome {
        let final_text = if self.texts.is_empty() {
            None
        } else {
            Some(self.texts.join("\n\n"))
        };
        let error = match self.fatal_error {
            Some(error) => Some(error),
            None if final_text.is_none() => self.soft_error,
            None => None,
        };
        let invalid = self.invalid.or_else(|| {
            (self.saw_structured && error.is_none() && final_text.is_none())
                .then(|| "в JSONL-выводе OpenCode нет события text с итоговым ответом".to_string())
        });
        ParseOutcome {
            final_text,
            error,
            usage: self.usage.into_usage(),
            saw_structured: self.saw_structured,
            invalid,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invocation(
        access: AccessMode,
        model: Option<&str>,
        extra: &[String],
        prompt: &str,
    ) -> Invocation {
        OpenCodeAdapter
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
    fn read_only_uses_plan_agent() {
        let inv = invocation(AccessMode::ReadOnly, None, &[], "проверь diff");
        assert_eq!(
            inv.args,
            [
                "run",
                "--format",
                "json",
                "--agent",
                "plan",
                "--",
                "проверь diff"
            ]
        );
        assert!(inv.stdin.is_none());
    }

    #[test]
    fn workspace_write_uses_default_agent_without_auto() {
        let inv = invocation(
            AccessMode::WorkspaceWrite,
            Some("anthropic/claude-sonnet-5-5"),
            &[],
            "исправь",
        );
        assert_eq!(
            inv.args,
            [
                "run",
                "--format",
                "json",
                "--model",
                "anthropic/claude-sonnet-5-5",
                "--",
                "исправь"
            ]
        );
        assert!(
            !inv.args
                .iter()
                .any(|arg| arg.as_str() == "--auto" || arg.as_str() == "plan")
        );
        assert!(!inv.args.iter().any(|arg| arg.as_str() == "--agent"));
    }

    #[test]
    fn full_access_adds_auto() {
        let inv = invocation(AccessMode::FullAccess, None, &[], "сделай");
        assert_eq!(
            inv.args,
            ["run", "--format", "json", "--auto", "--", "сделай"]
        );
    }

    #[test]
    fn prompt_after_double_dash_cannot_be_a_flag() {
        let evil = "--auto --agent=build";
        let inv = invocation(AccessMode::ReadOnly, None, &[], evil);
        let separator = inv.args.iter().position(|arg| arg == "--").unwrap();
        assert_eq!(separator, inv.args.len() - 2);
        assert_eq!(inv.args.last().map(String::as_str), Some(evil));
        assert_eq!(inv.args.iter().filter(|arg| *arg == "--auto").count(), 0);
        // Флаг агента задан ровно один раз, до разделителя.
        let agent_flag = inv.args.iter().position(|arg| arg == "--agent").unwrap();
        assert!(agent_flag < separator);
        assert_eq!(inv.args.iter().filter(|arg| *arg == "--agent").count(), 1);
    }

    #[test]
    fn extra_args_go_before_separator() {
        let extra = vec!["--title".to_string(), "Ревью".to_string()];
        let inv = invocation(AccessMode::ReadOnly, None, &extra, "задача");
        assert_eq!(
            inv.args,
            [
                "run",
                "--format",
                "json",
                "--agent",
                "plan",
                "--title",
                "Ревью",
                "--",
                "задача"
            ]
        );
    }

    #[test]
    fn parses_text_tool_usage_and_errors() {
        let lines = [
            r#"{"type":"step_start","timestamp":1,"sessionID":"ses_1","part":{"type":"step-start"}}"#,
            r#"{"type":"tool_use","timestamp":2,"sessionID":"ses_1","part":{"type":"tool","tool":"bash","state":{"status":"running"}}}"#,
            r#"{"type":"tool_use","timestamp":3,"sessionID":"ses_1","part":{"type":"tool","tool":"bash","state":{"status":"completed"}}}"#,
            r#"{"type":"text","timestamp":4,"sessionID":"ses_1","part":{"type":"text","text":"Первая часть ответа."}}"#,
            r#"{"type":"text","timestamp":5,"sessionID":"ses_1","part":{"type":"text","text":"Вторая часть."}}"#,
            r#"{"type":"step_finish","timestamp":6,"sessionID":"ses_1","part":{"type":"step-finish","reason":"stop","cost":0.0125,"tokens":{"input":1000,"output":200,"reasoning":0,"cache":{"read":300,"write":0}}}}"#,
            r#"{"type":"step_finish","timestamp":7,"sessionID":"ses_1","part":{"type":"step-finish","reason":"stop","cost":0.0025,"tokens":{"input":100,"output":50,"cache":{"read":0,"write":0}}}}"#,
        ];
        let mut parser = OpenCodeParser::default();
        let mut events = Vec::new();
        for line in lines {
            events.extend(parser.feed_line(line));
        }
        let outcome = parser.finish_outcome(Some(0), "");

        assert_eq!(
            outcome.final_text.as_deref(),
            Some("Первая часть ответа.\n\nВторая часть.")
        );
        assert!(outcome.error.is_none());
        assert!(outcome.saw_structured);
        let usage = outcome.usage.unwrap();
        assert_eq!(usage.input_tokens, Some(1100));
        assert_eq!(usage.output_tokens, Some(250));
        assert_eq!(usage.total_tokens, Some(1350));
        assert_eq!(usage.cached_input_tokens, Some(300));
        assert!((usage.cost_usd.unwrap() - 0.015).abs() < 1e-9);

        let progress: Vec<String> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::Progress { message } => Some(message.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(progress, ["инструмент: bash"]);
    }

    #[test]
    fn duplicate_text_events_are_not_doubled() {
        let mut parser = OpenCodeParser::default();
        parser.feed_line(r#"{"type":"text","part":{"type":"text","text":"Ответ"}}"#);
        parser.feed_line(r#"{"type":"text","part":{"type":"text","text":"Ответ"}}"#);
        let outcome = parser.finish_outcome(Some(0), "");
        assert_eq!(outcome.final_text.as_deref(), Some("Ответ"));
    }

    #[test]
    fn error_event_is_fatal() {
        let mut parser = OpenCodeParser::default();
        parser.feed_line(r#"{"type":"text","part":{"type":"text","text":"начало"}}"#);
        let events =
            parser.feed_line(r#"{"type":"error","error":{"message":"Provider quota exceeded"}}"#);
        assert_eq!(events, [AgentEvent::error("Provider quota exceeded")]);
        let outcome = parser.finish_outcome(Some(1), "");
        assert_eq!(outcome.error.as_deref(), Some("Provider quota exceeded"));
    }

    #[test]
    fn extra_args_cannot_override_agent_or_auto_approve() {
        let forbidden: &[&[&str]] = &[
            &["--agent", "build"],
            &["--agent=build"],
            &["--auto"],
            &["--auto=true"],
            &["--dangerously-skip-permissions"],
        ];
        for args in forbidden {
            let extra: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
            let err = OpenCodeAdapter
                .validate_extra_args(&extra)
                .unwrap_err()
                .to_string();
            assert!(err.contains("режим доступа"), "{args:?}: {err}");
            let result = OpenCodeAdapter.build_invocation(&InvocationContext {
                project: std::path::Path::new("."),
                prompt: "задача",
                access: AccessMode::ReadOnly,
                model: None,
                extra_args: &extra,
            });
            assert!(result.is_err(), "{args:?}");
        }

        let allowed: Vec<String> = ["--title", "Ревью"]
            .into_iter()
            .map(str::to_string)
            .collect();
        assert!(OpenCodeAdapter.validate_extra_args(&allowed).is_ok());
        let inv = invocation(AccessMode::ReadOnly, None, &allowed, "задача");
        assert!(inv.args.contains(&"--agent".to_string()));
        assert!(inv.args.contains(&"plan".to_string()));
        assert!(inv.args.contains(&"Ревью".to_string()));
        assert!(!inv.args.iter().any(|arg| arg == "--auto"));
    }

    #[test]
    fn non_json_lines_are_ignored() {
        let mut parser = OpenCodeParser::default();
        assert!(parser.feed_line("INFO server started").is_empty());
        let outcome = parser.finish_outcome(Some(0), "INFO server started");
        assert!(!outcome.saw_structured);
        assert!(outcome.final_text.is_none());
        assert!(outcome.invalid.is_none());
    }

    #[test]
    fn malformed_json_line_marks_response_invalid() {
        let mut parser = OpenCodeParser::default();
        assert!(
            parser
                .feed_line(r#"{"type":"text","part":{"text":"#)
                .is_empty()
        );
        let outcome = parser.finish_outcome(Some(0), "");
        assert!(!outcome.saw_structured);
        let invalid = outcome.invalid.expect("битый JSON должен пометить ответ");
        assert!(invalid.contains("некорректная JSON-строка"), "{invalid}");
        assert!(invalid.contains("OpenCode"), "{invalid}");
    }

    #[test]
    fn structured_output_without_text_is_invalid() {
        let mut parser = OpenCodeParser::default();
        parser.feed_line(r#"{"type":"step_start","part":{"type":"step-start"}}"#);
        parser.feed_line(r#"{"type":"step_finish","part":{"type":"step-finish"}}"#);
        let outcome = parser.finish_outcome(Some(0), "");
        assert!(outcome.saw_structured);
        assert!(outcome.final_text.is_none());
        let invalid = outcome.invalid.expect("нет text — ответ неполный");
        assert!(invalid.contains("text"), "{invalid}");
    }
}
