use serde_json::Value;
use vynx_core::{AccessMode, ProviderId, Usage};

use crate::adapter::{
    AgentAdapter, AgentError, Invocation, InvocationContext, reject_access_flags,
};
use crate::antigravity::parse_json_document;
use crate::parser::{AgentEvent, OutputParser, ParseOutcome, clean_text, extract_error, json_u64};

/// ZCode (GLM) CLI flags that alter execution mode or permissions.
const ZCODE_ACCESS_LONG_FLAGS: &[&str] = &["--mode", "--yolo", "--sandbox"];
const ZCODE_ACCESS_SHORT_FLAGS: &[&str] = &["-y"];

/// Adapter for Zhipu AI / Z.ai ZCode CLI (`zcode`, GLM models).
///
/// Headless invocation:
/// `zcode --json --mode <plan|auto-edit|yolo> [--model <m>] [extra] --prompt <task>`
pub struct ZcodeAdapter;

impl AgentAdapter for ZcodeAdapter {
    fn provider(&self) -> ProviderId {
        ProviderId::Zcode
    }

    fn default_program(&self) -> &'static str {
        "zcode"
    }

    fn login_hint(&self) -> &'static str {
        "configure ZCode via `zcode` or set ZAI_API_KEY / BIGMODEL_API_KEY in your environment"
    }

    fn validate_extra_args(&self, extra_args: &[String]) -> Result<(), AgentError> {
        reject_access_flags(
            ProviderId::Zcode,
            extra_args,
            ZCODE_ACCESS_LONG_FLAGS,
            ZCODE_ACCESS_SHORT_FLAGS,
        )
    }

    fn min_version(&self) -> &'static str {
        "0.1.0"
    }

    fn build_invocation(&self, ctx: &InvocationContext<'_>) -> Result<Invocation, AgentError> {
        self.validate_extra_args(ctx.extra_args)?;
        let mode = match ctx.access {
            AccessMode::ReadOnly => "plan",
            AccessMode::WorkspaceWrite => "auto-edit",
            AccessMode::FullAccess => "yolo",
        };
        let mut args: Vec<String> = vec!["--json".into(), "--mode".into(), mode.into()];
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
        Box::new(ZcodeParser)
    }
}

/// Parser for ZCode CLI `--json` responses (`{"sessionId", "response", ...}`).
#[derive(Debug, Default)]
pub struct ZcodeParser;

#[cfg(test)]
impl ZcodeParser {
    fn finish_outcome(self, exit_code: Option<i32>, stdout_raw: &str) -> ParseOutcome {
        OutputParser::finish(Box::new(self), exit_code, stdout_raw)
    }
}

impl OutputParser for ZcodeParser {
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
                "invalid JSON in ZCode output: response is truncated or not a JSON object"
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
            .get("response")
            .or_else(|| value.get("result"))
            .or_else(|| value.get("content"))
            .and_then(Value::as_str)
            .and_then(clean_text);
        let mut error = value.get("error").and_then(extract_error);
        if error.is_none() && is_error {
            error = result_text
                .clone()
                .or_else(|| Some("ZCode CLI reported an error".to_string()));
        }
        let final_text = if error.is_some() { None } else { result_text };
        let usage = zcode_usage(&value);
        let invalid = (error.is_none() && final_text.is_none())
            .then(|| "ZCode JSON response is missing a non-empty response field".to_string());

        ParseOutcome {
            final_text,
            error,
            usage,
            saw_structured: true,
            invalid,
        }
    }
}

fn zcode_usage(root: &Value) -> Option<Usage> {
    let usage = root.get("usage");
    let input_tokens = usage
        .and_then(|u| u.get("input_tokens").or_else(|| u.get("prompt_tokens")))
        .and_then(json_u64);
    let output_tokens = usage
        .and_then(|u| {
            u.get("output_tokens")
                .or_else(|| u.get("completion_tokens"))
        })
        .and_then(json_u64);
    let cached_input_tokens = usage
        .and_then(|u| {
            u.get("cached_input_tokens")
                .or_else(|| u.get("cache_read_input_tokens"))
        })
        .and_then(json_u64);
    let total_tokens = usage
        .and_then(|u| u.get("total_tokens"))
        .and_then(json_u64)
        .or_else(|| match (input_tokens, output_tokens) {
            (Some(i), Some(o)) => Some(i.saturating_add(o)),
            _ => None,
        });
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
        ZcodeAdapter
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
        let ro = invocation(AccessMode::ReadOnly, Some("glm-5.4"), &[], "plan");
        assert_eq!(
            ro.args,
            [
                "--json", "--mode", "plan", "--model", "glm-5.4", "--prompt", "plan"
            ]
        );
        let ww = invocation(AccessMode::WorkspaceWrite, None, &[], "edit");
        assert!(ww.args.windows(2).any(|p| p == ["--mode", "auto-edit"]));
        let fa = invocation(AccessMode::FullAccess, None, &[], "run");
        assert!(fa.args.windows(2).any(|p| p == ["--mode", "yolo"]));
    }

    #[test]
    fn rejects_access_escalation_flags_in_extra_args() {
        for flag in ["--mode=yolo", "--yolo", "-y", "--sandbox"] {
            let err = ZcodeAdapter
                .validate_extra_args(&[flag.to_string()])
                .unwrap_err()
                .to_string();
            assert!(err.contains("access mode"), "{flag}: {err}");
        }
    }

    #[test]
    fn parses_response_usage_and_errors() {
        let stdout = r#"{
            "sessionId": "sess-1",
            "response": "GLM analysis complete.",
            "usage": {
                "prompt_tokens": 80,
                "completion_tokens": 25
            }
        }"#;
        let outcome = ZcodeParser.finish_outcome(Some(0), stdout);
        assert_eq!(
            outcome.final_text.as_deref(),
            Some("GLM analysis complete.")
        );
        assert!(outcome.error.is_none());
        assert!(outcome.saw_structured);
        let usage = outcome.usage.unwrap();
        assert_eq!(usage.input_tokens, Some(80));
        assert_eq!(usage.output_tokens, Some(25));
        assert_eq!(usage.total_tokens, Some(105));

        let err_out = ZcodeParser.finish_outcome(Some(1), r#"{"error":"Invalid API key"}"#);
        assert_eq!(err_out.error.as_deref(), Some("Invalid API key"));
        assert!(err_out.final_text.is_none());

        let bad = ZcodeParser.finish_outcome(Some(0), "{\"response\": \"cut");
        assert!(bad.invalid.unwrap().contains("invalid JSON"));
    }
}
