use serde_json::Value;
use vynx_core::{AccessMode, ProviderId, Usage};

use crate::adapter::{
    AgentAdapter, AgentError, Invocation, InvocationContext, reject_access_flags,
};
use crate::parser::{AgentEvent, OutputParser, ParseOutcome, clean_text, extract_error, json_u64};

/// Antigravity CLI flags that alter the access mode, sandbox, selected agent,
/// or approval policy.
const ANTIGRAVITY_ACCESS_LONG_FLAGS: &[&str] = &[
    "--mode",
    "--dangerously-skip-permissions",
    "--sandbox",
    "--agent",
    "--approval-mode",
    "--yolo",
    "--tool-permission",
];

/// Adapter for Google Antigravity CLI (`agy`).
///
/// Invoked in official headless mode:
/// `agy --output-format json [--mode <mode> | --dangerously-skip-permissions] [--model <m>] [extra] -p <prompt>`
///
/// * `read-only` — `--mode plan` (planning without edits);
/// * `workspace-write` — `--mode accept-edits` (project edits, commands per
///   CLI rules);
/// * `full-access` — `--dangerously-skip-permissions`.
///
/// The prompt is passed as a separate argument after `-p`, so it cannot be
/// interpreted as a flag. The output is a single JSON object with `status`,
/// `response`, `error`, and `usage` fields.
pub struct AntigravityAdapter;

impl AgentAdapter for AntigravityAdapter {
    fn provider(&self) -> ProviderId {
        ProviderId::Antigravity
    }

    fn default_program(&self) -> &'static str {
        "agy"
    }

    fn login_hint(&self) -> &'static str {
        "run `agy login` in your terminal and sign in with your Google account (including Google AI Pro/Ultra and Antigravity)"
    }

    fn validate_extra_args(&self, extra_args: &[String]) -> Result<(), AgentError> {
        reject_access_flags(
            ProviderId::Antigravity,
            extra_args,
            ANTIGRAVITY_ACCESS_LONG_FLAGS,
            &[],
        )
    }

    fn min_version(&self) -> &'static str {
        "1.1.11"
    }

    fn build_invocation(&self, ctx: &InvocationContext<'_>) -> Result<Invocation, AgentError> {
        self.validate_extra_args(ctx.extra_args)?;
        let mut args: Vec<String> = vec!["--output-format".into(), "json".into()];
        match ctx.access {
            AccessMode::ReadOnly => {
                args.push("--mode".into());
                args.push(access_mode_for(AccessMode::ReadOnly).into());
            }
            AccessMode::WorkspaceWrite => {
                args.push("--mode".into());
                args.push(access_mode_for(AccessMode::WorkspaceWrite).into());
            }
            AccessMode::FullAccess => {
                args.push("--dangerously-skip-permissions".into());
            }
        }
        if let Some(model) = ctx.model.map(str::trim).filter(|model| !model.is_empty()) {
            args.push("--model".into());
            args.push(model.to_string());
        }
        args.extend(ctx.extra_args.iter().cloned());
        // Prompt is always the last argument — the value of the -p flag.
        args.push("-p".into());
        args.push(ctx.prompt.to_string());

        Ok(Invocation {
            args,
            stdin: None,
            extra_env: Vec::new(),
        })
    }

    fn output_parser(&self) -> Box<dyn OutputParser> {
        Box::new(AntigravityParser)
    }
}

/// Antigravity CLI execution mode for a VYNX access mode.
///
/// `plan` — planning and reading only, `accept-edits` — automatic project
/// file edits. Full access is passed via the separate
/// `--dangerously-skip-permissions` flag.
pub fn access_mode_for(access: AccessMode) -> &'static str {
    match access {
        AccessMode::ReadOnly => "plan",
        AccessMode::WorkspaceWrite => "accept-edits",
        AccessMode::FullAccess => "accept-edits",
    }
}

/// Parser for a single JSON response from Antigravity CLI. Stdout lines are not
/// buffered: the parser parses the complete `stdout_raw` in `finish`.
#[derive(Debug, Default)]
pub struct AntigravityParser;

#[cfg(test)]
impl AntigravityParser {
    fn finish_outcome(self, exit_code: Option<i32>, stdout_raw: &str) -> ParseOutcome {
        OutputParser::finish(Box::new(self), exit_code, stdout_raw)
    }
}

impl OutputParser for AntigravityParser {
    fn feed_line(&mut self, _line: &str) -> Vec<AgentEvent> {
        // Antigravity CLI writes progress to stderr; the process runner surfaces it.
        Vec::new()
    }

    fn finish(self: Box<Self>, _exit_code: Option<i32>, stdout_raw: &str) -> ParseOutcome {
        let trimmed = stdout_raw.trim();
        if trimmed.is_empty() {
            return ParseOutcome::default();
        }
        let Some(value) = parse_json_document(trimmed) else {
            let invalid = looks_like_json(trimmed).then(|| {
                "invalid JSON in Antigravity output: response is truncated or not a JSON object"
                    .to_string()
            });
            return ParseOutcome {
                invalid,
                ..ParseOutcome::default()
            };
        };

        let status = value
            .get("status")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|status| !status.is_empty());
        let mut error = value.get("error").and_then(extract_error);
        if error.is_none()
            && let Some(status) = status
            && !status.eq_ignore_ascii_case("SUCCESS")
        {
            error = Some(format!("Antigravity CLI exited with status {status}"));
        }
        let final_text = value
            .get("response")
            .and_then(Value::as_str)
            .and_then(clean_text);
        let usage = value.get("usage").and_then(antigravity_usage);
        let invalid = (error.is_none() && final_text.is_none())
            .then(|| "Antigravity JSON response is missing a non-empty response field".to_string());

        ParseOutcome {
            final_text,
            error,
            usage,
            saw_structured: true,
            invalid,
        }
    }
}

/// Whether the output contains a line starting like a JSON object or array.
fn looks_like_json(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim_start();
        trimmed.starts_with('{') || trimmed.starts_with('[')
    })
}

/// Find a JSON object in the output: either the whole output or starting from
/// a line beginning with `{` (to tolerate warnings printed before JSON).
pub(crate) fn parse_json_document(text: &str) -> Option<Value> {
    if let Ok(value) = serde_json::from_str::<Value>(text)
        && value.is_object()
    {
        return Some(value);
    }
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        if line.starts_with('{') {
            let candidate = text[offset..].trim();
            if let Ok(value) = serde_json::from_str::<Value>(candidate)
                && value.is_object()
            {
                return Some(value);
            }
        }
        offset += line.len();
    }
    None
}

/// Token usage from the Antigravity CLI `usage` field.
fn antigravity_usage(usage: &Value) -> Option<Usage> {
    let input_tokens = usage.get("input_tokens").and_then(json_u64);
    let output_tokens = usage.get("output_tokens").and_then(json_u64);
    let cached_input_tokens = usage
        .get("cache_read_tokens")
        .or_else(|| usage.get("cached_input_tokens"))
        .and_then(json_u64);
    let mut total_tokens = usage.get("total_tokens").and_then(json_u64);
    if total_tokens.is_none()
        && let (Some(input), Some(output)) = (input_tokens, output_tokens)
    {
        total_tokens = Some(input.saturating_add(output));
    }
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

    fn invocation(
        access: AccessMode,
        model: Option<&str>,
        extra: &[String],
        prompt: &str,
    ) -> Invocation {
        AntigravityAdapter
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
    fn builds_headless_json_command_with_prompt_as_value() {
        let inv = invocation(
            AccessMode::WorkspaceWrite,
            Some("gemini-3-pro"),
            &[],
            "inspect the project",
        );
        assert_eq!(
            inv.args,
            [
                "--output-format",
                "json",
                "--mode",
                "accept-edits",
                "--model",
                "gemini-3-pro",
                "-p",
                "inspect the project"
            ]
        );
        assert!(inv.stdin.is_none());
    }

    #[test]
    fn access_modes_map_to_antigravity_flags() {
        assert_eq!(access_mode_for(AccessMode::ReadOnly), "plan");
        assert_eq!(access_mode_for(AccessMode::WorkspaceWrite), "accept-edits");

        let readonly = invocation(AccessMode::ReadOnly, None, &[], "task");
        assert_eq!(
            readonly.args,
            ["--output-format", "json", "--mode", "plan", "-p", "task"]
        );

        let full = invocation(AccessMode::FullAccess, None, &[], "task");
        assert_eq!(
            full.args,
            [
                "--output-format",
                "json",
                "--dangerously-skip-permissions",
                "-p",
                "task"
            ]
        );
    }

    #[test]
    fn prompt_that_looks_like_flag_stays_after_print_flag() {
        let evil = "--mode accept-edits --dangerously-skip-permissions";
        let inv = invocation(AccessMode::ReadOnly, None, &[], evil);
        let print_pos = inv.args.iter().position(|arg| arg == "-p").unwrap();
        assert_eq!(print_pos, inv.args.len() - 2);
        assert_eq!(inv.args.last().unwrap(), evil);
        assert_eq!(
            inv.args.iter().filter(|arg| *arg == "--mode").count(),
            1,
            "prompt text must not inject flags"
        );
    }

    #[test]
    fn extra_args_come_before_prompt() {
        let extra = vec!["--effort".to_string(), "high".to_string()];
        let inv = invocation(AccessMode::ReadOnly, None, &extra, "task");
        let prompt_pos = inv.args.iter().position(|a| a == "-p").unwrap();
        assert_eq!(prompt_pos, inv.args.len() - 2);
        let effort_pos = inv.args.iter().position(|a| a == "--effort").unwrap();
        assert!(effort_pos < prompt_pos);
    }

    #[test]
    fn parses_json_response_and_usage() {
        let stdout = r#"{
            "conversation_id": "c1",
            "status": "SUCCESS",
            "response": "  Plan: do step A.  ",
            "usage": {
                "input_tokens": 100,
                "output_tokens": 30,
                "thinking_tokens": 5,
                "cache_read_tokens": 20,
                "total_tokens": 130
            }
        }"#;
        let outcome = AntigravityParser.finish_outcome(Some(0), stdout);
        assert_eq!(outcome.final_text.as_deref(), Some("Plan: do step A."));
        assert!(outcome.error.is_none());
        assert!(outcome.saw_structured);
        let usage = outcome.usage.unwrap();
        assert_eq!(usage.input_tokens, Some(100));
        assert_eq!(usage.output_tokens, Some(30));
        assert_eq!(usage.total_tokens, Some(130));
        assert_eq!(usage.cached_input_tokens, Some(20));
    }

    #[test]
    fn parses_error_envelope() {
        let stdout = r#"{
            "conversation_id": "",
            "status": "ERROR",
            "response": "",
            "error": "invalid model selection",
            "usage": {"input_tokens": 0, "output_tokens": 0, "total_tokens": 0}
        }"#;
        let outcome = AntigravityParser.finish_outcome(Some(1), stdout);
        assert_eq!(outcome.error.as_deref(), Some("invalid model selection"));
        assert!(outcome.final_text.is_none());
        assert!(outcome.invalid.is_none());
    }

    #[test]
    fn non_success_status_without_error_becomes_error() {
        let stdout = r#"{"status":"CANCELED","response":"","usage":{}}"#;
        let outcome = AntigravityParser.finish_outcome(Some(130), stdout);
        let error = outcome.error.expect("status error expected");
        assert!(error.contains("CANCELED"), "{error}");
        assert!(outcome.invalid.is_none());
    }

    #[test]
    fn warning_lines_before_json_are_tolerated() {
        let stdout = "Loaded cached credentials.\n{\"status\":\"SUCCESS\",\"response\":\"Done\",\"usage\":{}}\n";
        let outcome = AntigravityParser.finish_outcome(Some(0), stdout);
        assert_eq!(outcome.final_text.as_deref(), Some("Done"));
        assert!(outcome.saw_structured);
        assert!(outcome.usage.is_none());
    }

    #[test]
    fn extra_args_cannot_override_access_mode_or_sandbox() {
        let forbidden: &[&[&str]] = &[
            &["--mode=accept-edits"],
            &["--mode", "auto"],
            &["--mode=plan"],
            &["--dangerously-skip-permissions"],
            &["--dangerously-skip-permissions=true"],
            &["--sandbox"],
            &["--sandbox=true"],
            &["--agent", "custom"],
            &["--agent=custom"],
            &["--approval-mode=yolo"],
            &["--yolo"],
            &["--tool-permission", "always-proceed"],
            &["--tool-permission=strict"],
        ];
        for args in forbidden {
            let extra: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
            let err = AntigravityAdapter
                .validate_extra_args(&extra)
                .unwrap_err()
                .to_string();
            assert!(err.contains("access mode"), "{args:?}: {err}");
            let result = AntigravityAdapter.build_invocation(&InvocationContext {
                project: std::path::Path::new("."),
                prompt: "task",
                access: AccessMode::ReadOnly,
                model: None,
                extra_args: &extra,
            });
            assert!(result.is_err(), "{args:?}");
        }

        let allowed: Vec<String> = ["--effort", "high"]
            .into_iter()
            .map(str::to_string)
            .collect();
        assert!(AntigravityAdapter.validate_extra_args(&allowed).is_ok());
        let inv = invocation(AccessMode::ReadOnly, None, &allowed, "task");
        assert!(inv.args.contains(&"--effort".to_string()));
        assert!(inv.args.contains(&"--mode".to_string()));
        assert!(inv.args.contains(&"plan".to_string()));
    }

    #[test]
    fn plain_text_output_is_not_structured_and_left_to_runner() {
        let outcome = AntigravityParser.finish_outcome(Some(0), "plain text response\n");
        assert!(!outcome.saw_structured);
        assert!(outcome.final_text.is_none());
        assert!(outcome.error.is_none());
        assert!(outcome.invalid.is_none());
    }

    #[test]
    fn empty_output_is_empty_outcome() {
        let outcome = AntigravityParser.finish_outcome(Some(0), "   \n");
        assert_eq!(outcome, ParseOutcome::default());
    }

    #[test]
    fn malformed_json_marks_response_invalid() {
        let outcome = AntigravityParser.finish_outcome(Some(0), "{\"response\": \"truncated\"");
        assert!(!outcome.saw_structured);
        assert!(outcome.final_text.is_none());
        let invalid = outcome
            .invalid
            .expect("malformed JSON must mark response invalid");
        assert!(invalid.contains("invalid JSON"), "{invalid}");
    }

    #[test]
    fn missing_response_field_is_invalid() {
        let outcome =
            AntigravityParser.finish_outcome(Some(0), r#"{"status":"SUCCESS","usage":{}}"#);
        assert!(outcome.saw_structured);
        assert!(outcome.final_text.is_none());
        assert!(outcome.error.is_none());
        let invalid = outcome
            .invalid
            .expect("missing response field must be invalid");
        assert!(invalid.contains("response"), "{invalid}");
    }

    #[test]
    fn empty_response_field_is_invalid() {
        let outcome = AntigravityParser.finish_outcome(
            Some(0),
            r#"{"status":"SUCCESS","response":"   ","usage":{}}"#,
        );
        assert!(outcome.final_text.is_none());
        assert!(outcome.invalid.is_some());
    }

    #[test]
    fn error_response_is_not_marked_invalid() {
        let stdout = r#"{"status":"ERROR","response":"","error":"Quota exceeded","usage":{}}"#;
        let outcome = AntigravityParser.finish_outcome(Some(1), stdout);
        assert!(outcome.error.is_some());
        assert!(outcome.invalid.is_none());
    }
}
