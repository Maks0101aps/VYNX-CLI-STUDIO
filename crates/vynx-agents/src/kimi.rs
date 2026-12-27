use serde_json::Value;
use vynx_core::{AccessMode, ProviderId, Usage};

use crate::adapter::{
    AgentAdapter, AgentError, Invocation, InvocationContext, reject_access_flags,
};
use crate::parser::{
    AgentEvent, OutputParser, ParseOutcome, clean_text, extract_error, json_u64, parse_json_line,
};

/// Kimi Code CLI flags that alter permission mode or autonomy.
const KIMI_ACCESS_LONG_FLAGS: &[&str] = &[
    "--yolo",
    "--plan",
    "--permission-mode",
    "--afk",
    "--sandbox",
];
const KIMI_ACCESS_SHORT_FLAGS: &[&str] = &["-y"];

/// Adapter for Moonshot AI Kimi Code CLI (`kimi`).
///
/// Headless invocation:
/// `kimi --print --output-format stream-json [--plan | --yolo] [--model <m>] [extra] --prompt <task>`
pub struct KimiAdapter;

impl AgentAdapter for KimiAdapter {
    fn provider(&self) -> ProviderId {
        ProviderId::Kimi
    }

    fn default_program(&self) -> &'static str {
        "kimi"
    }

    fn login_hint(&self) -> &'static str {
        "run `kimi login` in your terminal and sign in with your Moonshot / Kimi account"
    }

    fn validate_extra_args(&self, extra_args: &[String]) -> Result<(), AgentError> {
        reject_access_flags(
            ProviderId::Kimi,
            extra_args,
            KIMI_ACCESS_LONG_FLAGS,
            KIMI_ACCESS_SHORT_FLAGS,
        )
    }

    fn min_version(&self) -> &'static str {
        "0.1.0"
    }

    fn build_invocation(&self, ctx: &InvocationContext<'_>) -> Result<Invocation, AgentError> {
        self.validate_extra_args(ctx.extra_args)?;
        let mut args: Vec<String> = vec![
            "--print".into(),
            "--output-format".into(),
            "stream-json".into(),
        ];
        match ctx.access {
            AccessMode::ReadOnly => args.push("--plan".into()),
            AccessMode::WorkspaceWrite => {}
            AccessMode::FullAccess => args.push("--yolo".into()),
        }
        if let Some(model) = ctx.model.map(str::trim).filter(|m| !m.is_empty()) {
            args.push("--model".into());
            args.push(model.to_string());
        }
        args.extend(ctx.extra_args.iter().cloned());
        args.push("--prompt".into());
        args.push(ctx.prompt.to_string());

        Ok(Invocation {
            args,
            stdin: None,
            extra_env: Vec::new(),
        })
    }

    fn output_parser(&self) -> Box<dyn OutputParser> {
        Box::new(KimiParser::default())
    }
}

/// Parser for Kimi Code CLI `--output-format stream-json` JSONL events.
#[derive(Debug, Default)]
pub struct KimiParser {
    saw_structured: bool,
    malformed: bool,
    chunks: Vec<String>,
    final_result: Option<String>,
    error: Option<String>,
    usage: Usage,
}

#[cfg(test)]
impl KimiParser {
    fn finish_outcome(self, exit_code: Option<i32>, stdout_raw: &str) -> ParseOutcome {
        OutputParser::finish(Box::new(self), exit_code, stdout_raw)
    }
}

impl KimiParser {
    fn record_usage(&mut self, root: &Value) {
        let usage = root.get("usage").unwrap_or(root);
        if let Some(v) = usage
            .get("input_tokens")
            .or_else(|| usage.get("prompt_tokens"))
            .and_then(json_u64)
        {
            self.usage.input_tokens = Some(v);
        }
        if let Some(v) = usage
            .get("output_tokens")
            .or_else(|| usage.get("completion_tokens"))
            .and_then(json_u64)
        {
            self.usage.output_tokens = Some(v);
        }
        if let Some(v) = usage
            .get("cached_input_tokens")
            .or_else(|| usage.get("cache_read_input_tokens"))
            .and_then(json_u64)
        {
            self.usage.cached_input_tokens = Some(v);
        }
        if let Some(v) = usage.get("total_tokens").and_then(json_u64) {
            self.usage.total_tokens = Some(v);
        } else if let (Some(i), Some(o)) = (self.usage.input_tokens, self.usage.output_tokens) {
            self.usage.total_tokens = Some(i.saturating_add(o));
        }
        if let Some(cost) = root
            .get("total_cost_usd")
            .or_else(|| root.get("cost_usd"))
            .and_then(Value::as_f64)
            .filter(|c| c.is_finite() && *c >= 0.0)
        {
            self.usage.cost_usd = Some(cost);
        }
    }
}

impl OutputParser for KimiParser {
    fn feed_line(&mut self, line: &str) -> Vec<AgentEvent> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        let Some(value) = parse_json_line(trimmed) else {
            if trimmed.starts_with('{') {
                self.malformed = true;
            }
            return Vec::new();
        };
        self.saw_structured = true;
        self.record_usage(&value);

        let mut events = Vec::new();
        let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
        let is_error = value
            .get("is_error")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        if kind == "error" || is_error {
            let msg = value
                .get("error")
                .and_then(extract_error)
                .or_else(|| {
                    value
                        .get("message")
                        .or_else(|| value.get("result"))
                        .and_then(Value::as_str)
                        .and_then(clean_text)
                })
                .unwrap_or_else(|| "Kimi Code CLI reported an error".to_string());
            self.error = Some(msg.clone());
            events.push(AgentEvent::error(msg));
            return events;
        }

        if let Some(err) = value.get("error").and_then(extract_error) {
            self.error = Some(err.clone());
            events.push(AgentEvent::error(err));
            return events;
        }

        if kind == "tool_use" || kind == "tool_call" {
            if let Some(name) = value
                .get("name")
                .or_else(|| value.get("tool"))
                .and_then(Value::as_str)
                .and_then(clean_text)
            {
                events.push(AgentEvent::progress(format!("tool: {name}")));
            }
            return events;
        }

        if let Some(res) = value
            .get("result")
            .or_else(|| value.get("response"))
            .and_then(Value::as_str)
            .and_then(clean_text)
        {
            self.final_result = Some(res);
            return events;
        }

        if let Some(text) = value
            .get("text")
            .or_else(|| value.get("delta"))
            .or_else(|| value.get("content"))
            .and_then(Value::as_str)
            .and_then(clean_text)
        {
            self.chunks.push(text);
        }

        events
    }

    fn finish(self: Box<Self>, _exit_code: Option<i32>, _stdout_raw: &str) -> ParseOutcome {
        if self.malformed {
            return ParseOutcome {
                error: self.error,
                usage: self.usage.into_option(),
                saw_structured: self.saw_structured,
                invalid: Some("invalid JSON line in Kimi Code stream-json output".to_string()),
                ..ParseOutcome::default()
            };
        }
        let final_text = if self.error.is_some() {
            None
        } else {
            self.final_result.or_else(|| {
                let joined = self.chunks.join("");
                clean_text(&joined)
            })
        };
        let invalid = (self.saw_structured && self.error.is_none() && final_text.is_none())
            .then(|| "Kimi Code stream-json output ended without a final response".to_string());
        ParseOutcome {
            final_text,
            error: self.error,
            usage: self.usage.into_option(),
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
        KimiAdapter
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
    fn builds_stream_json_command_for_all_access_modes() {
        let ro = invocation(AccessMode::ReadOnly, Some("kimi-k2.5"), &[], "review");
        assert_eq!(
            ro.args,
            [
                "--print",
                "--output-format",
                "stream-json",
                "--plan",
                "--model",
                "kimi-k2.5",
                "--prompt",
                "review"
            ]
        );
        let ww = invocation(AccessMode::WorkspaceWrite, None, &[], "edit");
        assert!(!ww.args.contains(&"--plan".to_string()));
        assert!(!ww.args.contains(&"--yolo".to_string()));
        let fa = invocation(AccessMode::FullAccess, None, &[], "run");
        assert!(fa.args.contains(&"--yolo".to_string()));
    }

    #[test]
    fn rejects_access_escalation_flags_in_extra_args() {
        for flag in ["--yolo", "--plan", "-y", "--permission-mode=auto"] {
            let err = KimiAdapter
                .validate_extra_args(&[flag.to_string()])
                .unwrap_err()
                .to_string();
            assert!(err.contains("access mode"), "{flag}: {err}");
        }
    }

    #[test]
    fn parses_stream_json_chunks_usage_and_errors() {
        let mut parser = KimiParser::default();
        let ev1 = parser.feed_line(r#"{"type":"tool_use","name":"read_file"}"#);
        assert!(
            matches!(ev1.as_slice(), [AgentEvent::Progress { message }] if message == "tool: read_file")
        );
        let _ = parser.feed_line(r#"{"type":"text","content":"Kimi fixed "}"#);
        let _ = parser.feed_line(
            r#"{"type":"result","result":"Kimi fixed the bug.","usage":{"input_tokens":60,"output_tokens":18}}"#,
        );
        let outcome = parser.finish_outcome(Some(0), "");
        assert_eq!(outcome.final_text.as_deref(), Some("Kimi fixed the bug."));
        assert!(outcome.saw_structured);
        let usage = outcome.usage.unwrap();
        assert_eq!(usage.input_tokens, Some(60));
        assert_eq!(usage.output_tokens, Some(18));
        assert_eq!(usage.total_tokens, Some(78));

        let mut err_parser = KimiParser::default();
        let _ = err_parser.feed_line(r#"{"type":"error","message":"Rate limit exceeded"}"#);
        let err_out = err_parser.finish_outcome(Some(1), "");
        assert_eq!(err_out.error.as_deref(), Some("Rate limit exceeded"));
        assert!(err_out.final_text.is_none());
    }
}
