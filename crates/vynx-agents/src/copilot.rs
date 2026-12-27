use serde_json::Value;
use vynx_core::{AccessMode, ProviderId, Usage};

use crate::adapter::{
    AgentAdapter, AgentError, Invocation, InvocationContext, reject_access_flags,
};
use crate::antigravity::parse_json_document;
use crate::parser::{AgentEvent, OutputParser, ParseOutcome, clean_text, extract_error, json_u64};

/// GitHub Copilot CLI flags that alter tool permissions or path/URL boundaries.
const COPILOT_ACCESS_LONG_FLAGS: &[&str] = &[
    "--allow-all",
    "--allow-all-tools",
    "--allow-all-paths",
    "--allow-all-urls",
    "--allow-tool",
    "--deny-tool",
    "--yolo",
];
const COPILOT_ACCESS_SHORT_FLAGS: &[&str] = &["-y"];

/// Adapter for GitHub Copilot CLI (`copilot`, `@github/copilot`).
///
/// Headless invocation:
/// `copilot --output-format json [--deny-tool write --deny-tool shell | --allow-tool write | --allow-all] [--model <m>] [extra] -p <task>`
pub struct CopilotAdapter;

impl AgentAdapter for CopilotAdapter {
    fn provider(&self) -> ProviderId {
        ProviderId::Copilot
    }

    fn default_program(&self) -> &'static str {
        "copilot"
    }

    fn login_hint(&self) -> &'static str {
        "run `copilot login` (or `gh auth login`) in your terminal and sign in with your GitHub account"
    }

    fn validate_extra_args(&self, extra_args: &[String]) -> Result<(), AgentError> {
        reject_access_flags(
            ProviderId::Copilot,
            extra_args,
            COPILOT_ACCESS_LONG_FLAGS,
            COPILOT_ACCESS_SHORT_FLAGS,
        )
    }

    fn min_version(&self) -> &'static str {
        "0.1.0"
    }

    fn build_invocation(&self, ctx: &InvocationContext<'_>) -> Result<Invocation, AgentError> {
        self.validate_extra_args(ctx.extra_args)?;
        let mut args: Vec<String> = vec!["--output-format".into(), "json".into()];
        match ctx.access {
            AccessMode::ReadOnly => {
                args.push("--deny-tool".into());
                args.push("write".into());
                args.push("--deny-tool".into());
                args.push("shell".into());
            }
            AccessMode::WorkspaceWrite => {
                args.push("--allow-tool".into());
                args.push("write".into());
            }
            AccessMode::FullAccess => {
                args.push("--allow-all".into());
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
        Box::new(CopilotParser)
    }
}

/// Parser for GitHub Copilot CLI `--output-format json` responses.
#[derive(Debug, Default)]
pub struct CopilotParser;

#[cfg(test)]
impl CopilotParser {
    fn finish_outcome(self, exit_code: Option<i32>, stdout_raw: &str) -> ParseOutcome {
        OutputParser::finish(Box::new(self), exit_code, stdout_raw)
    }
}

impl OutputParser for CopilotParser {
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
                "invalid JSON in GitHub Copilot output: response is truncated or not a JSON object"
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
            .or_else(|| value.get("response"))
            .or_else(|| value.get("content"))
            .and_then(Value::as_str)
            .and_then(clean_text);
        let mut error = value.get("error").and_then(extract_error);
        if error.is_none() && is_error {
            error = result_text
                .clone()
                .or_else(|| Some("GitHub Copilot CLI reported an error".to_string()));
        }
        let final_text = if error.is_some() { None } else { result_text };
        let usage = copilot_usage(&value);
        let invalid = (error.is_none() && final_text.is_none()).then(|| {
            "GitHub Copilot JSON response is missing a non-empty result field".to_string()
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

fn copilot_usage(root: &Value) -> Option<Usage> {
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
        CopilotAdapter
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
            Some("claude-sonnet-4.5"),
            &[],
            "review",
        );
        assert_eq!(
            ro.args,
            [
                "--output-format",
                "json",
                "--deny-tool",
                "write",
                "--deny-tool",
                "shell",
                "--model",
                "claude-sonnet-4.5",
                "-p",
                "review"
            ]
        );
        let ww = invocation(AccessMode::WorkspaceWrite, None, &[], "edit");
        assert!(ww.args.windows(2).any(|p| p == ["--allow-tool", "write"]));
        let fa = invocation(AccessMode::FullAccess, None, &[], "run");
        assert!(fa.args.contains(&"--allow-all".to_string()));
    }

    #[test]
    fn rejects_access_escalation_flags_in_extra_args() {
        for flag in [
            "--allow-all",
            "--allow-all-tools",
            "--allow-tool=shell",
            "--yolo",
            "-y",
        ] {
            let err = CopilotAdapter
                .validate_extra_args(&[flag.to_string()])
                .unwrap_err()
                .to_string();
            assert!(err.contains("access mode"), "{flag}: {err}");
        }
    }

    #[test]
    fn parses_result_usage_and_errors() {
        let stdout = r#"{
            "result": "Copilot fixed the issue.",
            "usage": {
                "input_tokens": 90,
                "output_tokens": 30
            }
        }"#;
        let outcome = CopilotParser.finish_outcome(Some(0), stdout);
        assert_eq!(
            outcome.final_text.as_deref(),
            Some("Copilot fixed the issue.")
        );
        assert!(outcome.saw_structured);
        let usage = outcome.usage.unwrap();
        assert_eq!(usage.input_tokens, Some(90));
        assert_eq!(usage.output_tokens, Some(30));
        assert_eq!(usage.total_tokens, Some(120));

        let err_out = CopilotParser.finish_outcome(Some(1), r#"{"error":"GitHub token expired"}"#);
        assert_eq!(err_out.error.as_deref(), Some("GitHub token expired"));
    }
}
