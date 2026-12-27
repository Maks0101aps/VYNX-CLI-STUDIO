use serde_json::Value;
use vynx_core::{AccessMode, ProviderId, Usage};

use crate::adapter::{
    AgentAdapter, AgentError, Invocation, InvocationContext, reject_access_flags,
};
use crate::parser::{
    AgentEvent, OutputParser, ParseOutcome, clean_text, extract_error, json_u64, parse_json_line,
};

/// Kilo Code CLI flags that alter mode or auto-approval.
const KILO_ACCESS_LONG_FLAGS: &[&str] = &["--auto", "--yolo", "--mode", "--sandbox"];
const KILO_ACCESS_SHORT_FLAGS: &[&str] = &["-y", "-m"];

/// Adapter for Kilo Code CLI (`kilocode`, `@kilocode/cli`).
///
/// Headless invocation:
/// `kilocode run --json --mode <ask|code> [--auto] [--model <provider/model>] [extra] -- <task>`
pub struct KiloAdapter;

impl AgentAdapter for KiloAdapter {
    fn provider(&self) -> ProviderId {
        ProviderId::Kilo
    }

    fn default_program(&self) -> &'static str {
        "kilocode"
    }

    fn login_hint(&self) -> &'static str {
        "run `kilocode auth` in your terminal and sign in with your Kilo Code or provider account"
    }

    fn validate_extra_args(&self, extra_args: &[String]) -> Result<(), AgentError> {
        reject_access_flags(
            ProviderId::Kilo,
            extra_args,
            KILO_ACCESS_LONG_FLAGS,
            KILO_ACCESS_SHORT_FLAGS,
        )
    }

    fn min_version(&self) -> &'static str {
        "0.1.0"
    }

    fn build_invocation(&self, ctx: &InvocationContext<'_>) -> Result<Invocation, AgentError> {
        self.validate_extra_args(ctx.extra_args)?;
        let mut args: Vec<String> = vec!["run".into(), "--json".into()];
        match ctx.access {
            AccessMode::ReadOnly => {
                args.push("--mode".into());
                args.push("ask".into());
            }
            AccessMode::WorkspaceWrite => {
                args.push("--mode".into());
                args.push("code".into());
            }
            AccessMode::FullAccess => {
                args.push("--mode".into());
                args.push("code".into());
                args.push("--auto".into());
            }
        }
        if let Some(model) = ctx.model.map(str::trim).filter(|m| !m.is_empty()) {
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
        Box::new(KiloParser::default())
    }
}

/// Parser for Kilo Code CLI `kilocode run --json` NDJSON / JSON event stream.
#[derive(Debug, Default)]
pub struct KiloParser {
    saw_structured: bool,
    malformed: bool,
    last_text: Option<String>,
    error: Option<String>,
    usage: Usage,
}

#[cfg(test)]
impl KiloParser {
    fn finish_outcome(self, exit_code: Option<i32>, stdout_raw: &str) -> ParseOutcome {
        OutputParser::finish(Box::new(self), exit_code, stdout_raw)
    }
}

impl KiloParser {
    fn record_usage(&mut self, root: &Value) {
        let usage = root.get("usage").unwrap_or(root);
        if let Some(v) = usage
            .get("input_tokens")
            .or_else(|| usage.get("tokensIn"))
            .or_else(|| usage.get("prompt_tokens"))
            .and_then(json_u64)
        {
            self.usage.input_tokens = Some(v);
        }
        if let Some(v) = usage
            .get("output_tokens")
            .or_else(|| usage.get("tokensOut"))
            .or_else(|| usage.get("completion_tokens"))
            .and_then(json_u64)
        {
            self.usage.output_tokens = Some(v);
        }
        if let Some(v) = usage
            .get("cached_input_tokens")
            .or_else(|| usage.get("cacheReads"))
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
            .get("cost")
            .or_else(|| root.get("total_cost_usd"))
            .or_else(|| root.get("cost_usd"))
            .and_then(Value::as_f64)
            .filter(|c| c.is_finite() && *c >= 0.0)
        {
            self.usage.cost_usd = Some(cost);
        }
    }
}

impl OutputParser for KiloParser {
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
        let say = value.get("say").and_then(Value::as_str).unwrap_or("");

        if kind == "error" || say == "error" {
            let msg = value
                .get("error")
                .and_then(extract_error)
                .or_else(|| {
                    value
                        .get("text")
                        .or_else(|| value.get("message"))
                        .and_then(Value::as_str)
                        .and_then(clean_text)
                })
                .unwrap_or_else(|| "Kilo Code CLI reported an error".to_string());
            self.error = Some(msg.clone());
            events.push(AgentEvent::error(msg));
            return events;
        }

        if let Some(err) = value.get("error").and_then(extract_error) {
            self.error = Some(err.clone());
            events.push(AgentEvent::error(err));
            return events;
        }

        if say == "tool" || kind == "tool" || kind == "tool_use" {
            if let Some(name) = value
                .get("tool")
                .or_else(|| value.get("name"))
                .and_then(Value::as_str)
                .and_then(clean_text)
            {
                events.push(AgentEvent::progress(format!("tool: {name}")));
            }
            return events;
        }

        if let Some(text) = value
            .get("result")
            .or_else(|| value.get("response"))
            .or_else(|| value.get("text"))
            .or_else(|| value.get("content"))
            .and_then(Value::as_str)
            .and_then(clean_text)
        {
            self.last_text = Some(text);
        }

        events
    }

    fn finish(self: Box<Self>, _exit_code: Option<i32>, _stdout_raw: &str) -> ParseOutcome {
        if self.malformed {
            return ParseOutcome {
                error: self.error,
                usage: self.usage.into_option(),
                saw_structured: self.saw_structured,
                invalid: Some("invalid JSON line in Kilo Code output".to_string()),
                ..ParseOutcome::default()
            };
        }
        let final_text = if self.error.is_some() {
            None
        } else {
            self.last_text
        };
        let invalid = (self.saw_structured && self.error.is_none() && final_text.is_none())
            .then(|| "Kilo Code JSON output ended without a final response".to_string());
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
        KiloAdapter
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
    fn builds_headless_json_command_for_all_access_modes() {
        let ro = invocation(
            AccessMode::ReadOnly,
            Some("anthropic/claude-sonnet-4.6"),
            &[],
            "plan",
        );
        assert_eq!(
            ro.args,
            [
                "run",
                "--json",
                "--mode",
                "ask",
                "--model",
                "anthropic/claude-sonnet-4.6",
                "--",
                "plan"
            ]
        );
        let ww = invocation(AccessMode::WorkspaceWrite, None, &[], "edit");
        assert!(ww.args.windows(2).any(|p| p == ["--mode", "code"]));
        assert!(!ww.args.contains(&"--auto".to_string()));
        let fa = invocation(AccessMode::FullAccess, None, &[], "run");
        assert!(fa.args.contains(&"--auto".to_string()));
    }

    #[test]
    fn rejects_access_escalation_flags_in_extra_args() {
        for flag in ["--auto", "--yolo", "-y", "--mode=code", "-m"] {
            let err = KiloAdapter
                .validate_extra_args(&[flag.to_string()])
                .unwrap_err()
                .to_string();
            assert!(err.contains("access mode"), "{flag}: {err}");
        }
    }

    #[test]
    fn parses_ndjson_events_usage_and_errors() {
        let mut parser = KiloParser::default();
        let ev = parser.feed_line(r#"{"type":"tool","tool":"apply_diff"}"#);
        assert!(
            matches!(ev.as_slice(), [AgentEvent::Progress { message }] if message == "tool: apply_diff")
        );
        let _ = parser.feed_line(
            r#"{"type":"say","say":"completion_result","text":"Kilo Code fixed the build.","tokensIn":95,"tokensOut":32,"cost":0.0028}"#,
        );
        let outcome = parser.finish_outcome(Some(0), "");
        assert_eq!(
            outcome.final_text.as_deref(),
            Some("Kilo Code fixed the build.")
        );
        let usage = outcome.usage.unwrap();
        assert_eq!(usage.input_tokens, Some(95));
        assert_eq!(usage.output_tokens, Some(32));
        assert_eq!(usage.cost_usd, Some(0.0028));
    }
}
