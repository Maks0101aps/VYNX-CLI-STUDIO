use serde_json::Value;
use vynx_core::{AccessMode, ProviderId, Usage};

use crate::adapter::{
    AgentAdapter, AgentError, Invocation, InvocationContext, reject_access_flags,
};
use crate::antigravity::parse_json_document;
use crate::parser::{AgentEvent, OutputParser, ParseOutcome, clean_text, extract_error, json_u64};

/// Goose CLI flags that alter permission mode or extensions.
const GOOSE_ACCESS_LONG_FLAGS: &[&str] = &["--mode", "--with-extension", "--with-builtin"];

/// Adapter for Block Goose AI agent CLI (`goose`).
///
/// Headless invocation:
/// `GOOSE_MODE=<chat|smart_approve|auto> goose run --no-session --output-format json [--model <m>] [extra] --text <task>`
pub struct GooseAdapter;

impl AgentAdapter for GooseAdapter {
    fn provider(&self) -> ProviderId {
        ProviderId::Goose
    }

    fn default_program(&self) -> &'static str {
        "goose"
    }

    fn login_hint(&self) -> &'static str {
        "run `goose configure` in your terminal to choose a provider and API key"
    }

    fn validate_extra_args(&self, extra_args: &[String]) -> Result<(), AgentError> {
        reject_access_flags(ProviderId::Goose, extra_args, GOOSE_ACCESS_LONG_FLAGS, &[])
    }

    fn min_version(&self) -> &'static str {
        "0.1.0"
    }

    fn build_invocation(&self, ctx: &InvocationContext<'_>) -> Result<Invocation, AgentError> {
        self.validate_extra_args(ctx.extra_args)?;
        let goose_mode = match ctx.access {
            AccessMode::ReadOnly => "chat",
            AccessMode::WorkspaceWrite => "smart_approve",
            AccessMode::FullAccess => "auto",
        };
        let mut args: Vec<String> = vec![
            "run".into(),
            "--no-session".into(),
            "--output-format".into(),
            "json".into(),
        ];
        if let Some(model) = ctx.model.map(str::trim).filter(|m| !m.is_empty()) {
            args.push("--model".into());
            args.push(model.to_string());
        }
        args.extend(ctx.extra_args.iter().cloned());
        args.push("--text".into());
        args.push(ctx.prompt.to_string());

        Ok(Invocation {
            args,
            stdin: None,
            extra_env: vec![("GOOSE_MODE".to_string(), goose_mode.to_string())],
        })
    }

    fn output_parser(&self) -> Box<dyn OutputParser> {
        Box::new(GooseParser)
    }
}

/// Parser for Goose CLI `goose run --output-format json` responses.
#[derive(Debug, Default)]
pub struct GooseParser;

#[cfg(test)]
impl GooseParser {
    fn finish_outcome(self, exit_code: Option<i32>, stdout_raw: &str) -> ParseOutcome {
        OutputParser::finish(Box::new(self), exit_code, stdout_raw)
    }
}

impl OutputParser for GooseParser {
    fn feed_line(&mut self, _line: &str) -> Vec<AgentEvent> {
        Vec::new()
    }

    fn finish(self: Box<Self>, _exit_code: Option<i32>, stdout_raw: &str) -> ParseOutcome {
        let trimmed = stdout_raw.trim();
        if trimmed.is_empty() {
            return ParseOutcome::default();
        }
        let Some(value) = parse_json_document(trimmed) else {
            let looks_json = trimmed.lines().any(|line| {
                let t = line.trim_start();
                t.starts_with('{') || t.starts_with('[')
            });
            let invalid = looks_json.then(|| {
                "invalid JSON in Goose output: response is truncated or not a JSON object"
                    .to_string()
            });
            return ParseOutcome {
                invalid,
                ..ParseOutcome::default()
            };
        };

        let error = value.get("error").and_then(extract_error);
        let result_text = value
            .get("response")
            .or_else(|| value.get("result"))
            .and_then(Value::as_str)
            .and_then(clean_text)
            .or_else(|| extract_last_assistant_message(&value));
        let final_text = if error.is_some() { None } else { result_text };
        let usage = goose_usage(&value);
        let invalid = (error.is_none() && final_text.is_none())
            .then(|| "Goose JSON response is missing a non-empty response field".to_string());

        ParseOutcome {
            final_text,
            error,
            usage,
            saw_structured: true,
            invalid,
        }
    }
}

fn extract_last_assistant_message(root: &Value) -> Option<String> {
    let messages = root.get("messages").and_then(Value::as_array)?;
    for msg in messages.iter().rev() {
        let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
        if role != "assistant" {
            continue;
        }
        if let Some(s) = msg
            .get("content")
            .and_then(Value::as_str)
            .and_then(clean_text)
        {
            return Some(s);
        }
        if let Some(parts) = msg.get("content").and_then(Value::as_array) {
            let joined: Vec<&str> = parts
                .iter()
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect();
            if let Some(text) = clean_text(&joined.join("\n")) {
                return Some(text);
            }
        }
    }
    None
}

fn goose_usage(root: &Value) -> Option<Usage> {
    let usage = root.get("usage")?;
    let input_tokens = usage
        .get("input_tokens")
        .or_else(|| usage.get("prompt_tokens"))
        .and_then(json_u64);
    let output_tokens = usage
        .get("output_tokens")
        .or_else(|| usage.get("completion_tokens"))
        .and_then(json_u64);
    let total_tokens = usage.get("total_tokens").and_then(json_u64).or_else(|| {
        match (input_tokens, output_tokens) {
            (Some(i), Some(o)) => Some(i.saturating_add(o)),
            _ => None,
        }
    });
    Usage {
        input_tokens,
        output_tokens,
        total_tokens,
        cached_input_tokens: None,
        cost_usd: None,
    }
    .into_option()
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
        GooseAdapter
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
    fn builds_headless_json_command_with_goose_mode_env() {
        let ro = invocation(
            AccessMode::ReadOnly,
            Some("claude-sonnet-4-6"),
            &[],
            "audit",
        );
        assert_eq!(
            ro.args,
            [
                "run",
                "--no-session",
                "--output-format",
                "json",
                "--model",
                "claude-sonnet-4-6",
                "--text",
                "audit"
            ]
        );
        assert_eq!(ro.extra_env, [("GOOSE_MODE".into(), "chat".into())]);
        let fa = invocation(AccessMode::FullAccess, None, &[], "fix");
        assert_eq!(fa.extra_env, [("GOOSE_MODE".into(), "auto".into())]);
    }

    #[test]
    fn rejects_access_escalation_flags_in_extra_args() {
        let err = GooseAdapter
            .validate_extra_args(&["--mode=auto".to_string()])
            .unwrap_err()
            .to_string();
        assert!(err.contains("access mode"), "{err}");
    }

    #[test]
    fn parses_messages_array_and_usage() {
        let stdout = r#"{
            "messages": [
                {"role": "user", "content": [{"type": "text", "text": "Hi"}]},
                {"role": "assistant", "content": [{"type": "text", "text": "Goose completed the task."}]}
            ],
            "usage": {"input_tokens": 55, "output_tokens": 19}
        }"#;
        let outcome = GooseParser.finish_outcome(Some(0), stdout);
        assert_eq!(
            outcome.final_text.as_deref(),
            Some("Goose completed the task.")
        );
        assert_eq!(outcome.usage.unwrap().total_tokens, Some(74));
    }
}
