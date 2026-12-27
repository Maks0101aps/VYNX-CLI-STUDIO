use serde_json::Value;
use vynx_core::{AccessMode, ProviderId, Usage};

use crate::adapter::{
    AgentAdapter, AgentError, Invocation, InvocationContext, reject_access_flags,
};
use crate::antigravity::parse_json_document;
use crate::parser::{AgentEvent, OutputParser, ParseOutcome, clean_text, extract_error, json_u64};

/// Mistral Vibe CLI flags that alter agent policy or auto-approval.
const VIBE_ACCESS_LONG_FLAGS: &[&str] = &["--auto-approve", "--yolo", "--agent"];
const VIBE_ACCESS_SHORT_FLAGS: &[&str] = &["-y"];

/// Adapter for Mistral Vibe CLI (`vibe`, `mistral-vibe`).
///
/// Headless invocation:
/// `vibe --output json [--agent plan | --agent accept-edits | --auto-approve] [--model <m>] [extra] --prompt <task>`
pub struct VibeAdapter;

impl AgentAdapter for VibeAdapter {
    fn provider(&self) -> ProviderId {
        ProviderId::Vibe
    }

    fn default_program(&self) -> &'static str {
        "vibe"
    }

    fn login_hint(&self) -> &'static str {
        "run `vibe` to configure or set MISTRAL_API_KEY in your environment"
    }

    fn validate_extra_args(&self, extra_args: &[String]) -> Result<(), AgentError> {
        reject_access_flags(
            ProviderId::Vibe,
            extra_args,
            VIBE_ACCESS_LONG_FLAGS,
            VIBE_ACCESS_SHORT_FLAGS,
        )
    }

    fn min_version(&self) -> &'static str {
        "0.1.0"
    }

    fn build_invocation(&self, ctx: &InvocationContext<'_>) -> Result<Invocation, AgentError> {
        self.validate_extra_args(ctx.extra_args)?;
        let mut args: Vec<String> = vec!["--output".into(), "json".into()];
        match ctx.access {
            AccessMode::ReadOnly => {
                args.push("--agent".into());
                args.push("plan".into());
            }
            AccessMode::WorkspaceWrite => {
                args.push("--agent".into());
                args.push("accept-edits".into());
            }
            AccessMode::FullAccess => {
                args.push("--auto-approve".into());
            }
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
        Box::new(VibeParser)
    }
}

/// Parser for Mistral Vibe `--output json` responses.
#[derive(Debug, Default)]
pub struct VibeParser;

#[cfg(test)]
impl VibeParser {
    fn finish_outcome(self, exit_code: Option<i32>, stdout_raw: &str) -> ParseOutcome {
        OutputParser::finish(Box::new(self), exit_code, stdout_raw)
    }
}

impl OutputParser for VibeParser {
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
                "invalid JSON in Mistral Vibe output: response is truncated or not a JSON object"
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
            .or_else(|| value.get("content"))
            .and_then(Value::as_str)
            .and_then(clean_text);
        let final_text = if error.is_some() { None } else { result_text };
        let usage = vibe_usage(&value);
        let invalid = (error.is_none() && final_text.is_none()).then(|| {
            "Mistral Vibe JSON response is missing a non-empty response field".to_string()
        });

        ParseOutcome {
            final_text,
            error,
            usage,
            saw_structured: true,
            invalid,
        }
    }
}

fn vibe_usage(root: &Value) -> Option<Usage> {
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
    let cost_usd = root
        .get("cost_usd")
        .or_else(|| root.get("total_cost_usd"))
        .and_then(Value::as_f64)
        .filter(|c| c.is_finite() && *c >= 0.0);
    Usage {
        input_tokens,
        output_tokens,
        total_tokens,
        cached_input_tokens: None,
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
        VibeAdapter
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
        let ro = invocation(AccessMode::ReadOnly, Some("devstral-2"), &[], "plan");
        assert_eq!(
            ro.args,
            [
                "--output",
                "json",
                "--agent",
                "plan",
                "--model",
                "devstral-2",
                "--prompt",
                "plan"
            ]
        );
        let ww = invocation(AccessMode::WorkspaceWrite, None, &[], "edit");
        assert!(ww.args.windows(2).any(|p| p == ["--agent", "accept-edits"]));
        let fa = invocation(AccessMode::FullAccess, None, &[], "run");
        assert!(fa.args.contains(&"--auto-approve".to_string()));
    }

    #[test]
    fn rejects_access_escalation_flags_in_extra_args() {
        for flag in ["--auto-approve", "--yolo", "-y", "--agent=default"] {
            let err = VibeAdapter
                .validate_extra_args(&[flag.to_string()])
                .unwrap_err()
                .to_string();
            assert!(err.contains("access mode"), "{flag}: {err}");
        }
    }

    #[test]
    fn parses_response_usage_and_errors() {
        let stdout = r#"{"response":"Vibe refactored the module.","usage":{"prompt_tokens":64,"completion_tokens":21}}"#;
        let outcome = VibeParser.finish_outcome(Some(0), stdout);
        assert_eq!(
            outcome.final_text.as_deref(),
            Some("Vibe refactored the module.")
        );
        assert_eq!(outcome.usage.unwrap().total_tokens, Some(85));
    }
}
