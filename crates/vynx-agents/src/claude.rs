use serde_json::Value;
use vynx_core::{AccessMode, ProviderId, Usage};

use crate::adapter::{
    AgentAdapter, AgentError, Invocation, InvocationContext, reject_access_flags,
};
use crate::antigravity::parse_json_document;
use crate::parser::{AgentEvent, OutputParser, ParseOutcome, clean_text, extract_error, json_u64};

/// Claude Code CLI flags that alter permission mode, tool permissions, or sandbox.
const CLAUDE_ACCESS_LONG_FLAGS: &[&str] = &[
    "--permission-mode",
    "--dangerously-skip-permissions",
    "--allowedTools",
    "--allowed-tools",
    "--disallowedTools",
    "--disallowed-tools",
    "--tools",
    "--sandbox",
];

/// Adapter for Anthropic Claude Code CLI (`claude`).
///
/// Headless invocation:
/// `claude --output-format json [--permission-mode plan | --permission-mode acceptEdits | --dangerously-skip-permissions] [--model <m>] [extra] -p <task>`
pub struct ClaudeAdapter;

impl AgentAdapter for ClaudeAdapter {
    fn provider(&self) -> ProviderId {
        ProviderId::Claude
    }

    fn default_program(&self) -> &'static str {
        "claude"
    }

    fn login_hint(&self) -> &'static str {
        "run `claude login` in your terminal and sign in with your Anthropic account"
    }

    fn validate_extra_args(&self, extra_args: &[String]) -> Result<(), AgentError> {
        reject_access_flags(
            ProviderId::Claude,
            extra_args,
            CLAUDE_ACCESS_LONG_FLAGS,
            &[],
        )
    }

    fn min_version(&self) -> &'static str {
        "0.2.0"
    }

    fn build_invocation(&self, ctx: &InvocationContext<'_>) -> Result<Invocation, AgentError> {
        self.validate_extra_args(ctx.extra_args)?;
        let mut args: Vec<String> = vec!["--output-format".into(), "json".into()];
        match ctx.access {
            AccessMode::ReadOnly => {
                args.push("--permission-mode".into());
                args.push("plan".into());
            }
            AccessMode::WorkspaceWrite => {
                args.push("--permission-mode".into());
                args.push("acceptEdits".into());
            }
            AccessMode::FullAccess => {
                args.push("--dangerously-skip-permissions".into());
            }
        }
        if let Some(model) = ctx.model.map(str::trim).filter(|m| !m.is_empty()) {
            args.push("--model".into());
            args.push(model.to_string());
        }
        args.extend(ctx.extra_args.iter().cloned());
        args.push("-p".into());
        args.push(ctx.prompt.to_string());

        Ok(Invocation {
            args,
            stdin: None,
            extra_env: Vec::new(),
        })
    }

    fn output_parser(&self) -> Box<dyn OutputParser> {
        Box::new(ClaudeParser)
    }
}

/// Parser for Claude Code CLI `--output-format json` responses.
#[derive(Debug, Default)]
pub struct ClaudeParser;

#[cfg(test)]
impl ClaudeParser {
    fn finish_outcome(self, exit_code: Option<i32>, stdout_raw: &str) -> ParseOutcome {
        OutputParser::finish(Box::new(self), exit_code, stdout_raw)
    }
}

impl OutputParser for ClaudeParser {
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
                "invalid JSON in Claude Code output: response is truncated or not a JSON object"
                    .to_string()
            });
            return ParseOutcome {
                invalid,
                ..ParseOutcome::default()
            };
        };

        let is_error = value
            .get("is_error")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let result_text = value
            .get("result")
            .and_then(Value::as_str)
            .and_then(clean_text);
        let mut error = value.get("error").and_then(extract_error);
        if error.is_none() && is_error {
            error = result_text
                .clone()
                .or_else(|| Some("Claude Code CLI reported an error".to_string()));
        }
        let final_text = if error.is_some() { None } else { result_text };
        let usage = claude_usage(&value);
        let invalid = (error.is_none() && final_text.is_none())
            .then(|| "Claude Code JSON response is missing a non-empty result field".to_string());

        ParseOutcome {
            final_text,
            error,
            usage,
            saw_structured: true,
            invalid,
        }
    }
}

fn claude_usage(root: &Value) -> Option<Usage> {
    let usage = root.get("usage");
    let input_tokens = usage.and_then(|u| u.get("input_tokens")).and_then(json_u64);
    let output_tokens = usage
        .and_then(|u| u.get("output_tokens"))
        .and_then(json_u64);
    let cached_input_tokens = usage
        .and_then(|u| u.get("cache_read_input_tokens"))
        .and_then(json_u64);
    let total_tokens = match (input_tokens, output_tokens) {
        (Some(i), Some(o)) => Some(i.saturating_add(o)),
        _ => None,
    };
    let cost_usd = root
        .get("total_cost_usd")
        .or_else(|| root.get("cost_usd"))
        .and_then(Value::as_f64)
        .filter(|c| c.is_finite() && *c >= 0.0);
    Usage {
        input_tokens,
        output_tokens,
        total_tokens,
        cached_input_tokens,
        cost_usd,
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
        ClaudeAdapter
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
        let ro = invocation(AccessMode::ReadOnly, Some("claude-sonnet-4-6"), &[], "plan");
        assert_eq!(
            ro.args,
            [
                "--output-format",
                "json",
                "--permission-mode",
                "plan",
                "--model",
                "claude-sonnet-4-6",
                "-p",
                "plan"
            ]
        );
        let ww = invocation(AccessMode::WorkspaceWrite, None, &[], "edit");
        assert!(
            ww.args
                .windows(2)
                .any(|p| p == ["--permission-mode", "acceptEdits"])
        );
        let fa = invocation(AccessMode::FullAccess, None, &[], "run");
        assert!(
            fa.args
                .contains(&"--dangerously-skip-permissions".to_string())
        );
    }

    #[test]
    fn rejects_access_escalation_flags_in_extra_args() {
        for flag in [
            "--permission-mode=acceptEdits",
            "--dangerously-skip-permissions",
            "--allowedTools=Bash",
        ] {
            let err = ClaudeAdapter
                .validate_extra_args(&[flag.to_string()])
                .unwrap_err()
                .to_string();
            assert!(err.contains("access mode"), "{flag}: {err}");
        }
    }

    #[test]
    fn parses_result_usage_and_cost() {
        let stdout = r#"{
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "result": "Done implementing.",
            "total_cost_usd": 0.0042,
            "usage": {
                "input_tokens": 120,
                "output_tokens": 45,
                "cache_read_input_tokens": 30
            }
        }"#;
        let outcome = ClaudeParser.finish_outcome(Some(0), stdout);
        assert_eq!(outcome.final_text.as_deref(), Some("Done implementing."));
        assert!(outcome.error.is_none());
        assert!(outcome.saw_structured);
        let usage = outcome.usage.unwrap();
        assert_eq!(usage.input_tokens, Some(120));
        assert_eq!(usage.output_tokens, Some(45));
        assert_eq!(usage.total_tokens, Some(165));
        assert_eq!(usage.cached_input_tokens, Some(30));
        assert_eq!(usage.cost_usd, Some(0.0042));
    }

    #[test]
    fn parses_is_error_and_malformed_json() {
        let err_out = ClaudeParser.finish_outcome(
            Some(1),
            r#"{"is_error":true,"result":"Authentication required"}"#,
        );
        assert_eq!(err_out.error.as_deref(), Some("Authentication required"));
        assert!(err_out.final_text.is_none());

        let bad = ClaudeParser.finish_outcome(Some(0), "{\"result\": \"cut");
        assert!(bad.invalid.unwrap().contains("invalid JSON"));
    }
}
