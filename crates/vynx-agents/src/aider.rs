use serde_json::Value;
use vynx_core::{AccessMode, ProviderId, Usage};

use crate::adapter::{
    AgentAdapter, AgentError, Invocation, InvocationContext, reject_access_flags,
};
use crate::antigravity::parse_json_document;
use crate::parser::{AgentEvent, OutputParser, ParseOutcome, clean_text, extract_error, json_u64};

/// Aider CLI flags that alter chat mode or confirmation behavior.
const AIDER_ACCESS_LONG_FLAGS: &[&str] = &[
    "--chat-mode",
    "--yes",
    "--yes-always",
    "--auto-commits",
    "--shell-completions",
];
const AIDER_ACCESS_SHORT_FLAGS: &[&str] = &["-y"];

/// Adapter for Aider AI pair programming CLI (`aider`).
///
/// Headless invocation:
/// `aider --no-auto-commits --no-pretty --chat-mode <ask|code> [--yes-always] [--model <m>] [extra] --message <task>`
pub struct AiderAdapter;

impl AgentAdapter for AiderAdapter {
    fn provider(&self) -> ProviderId {
        ProviderId::Aider
    }

    fn default_program(&self) -> &'static str {
        "aider"
    }

    fn login_hint(&self) -> &'static str {
        "set OPENAI_API_KEY, ANTHROPIC_API_KEY, or provider key for `aider` (see aider.chat/docs)"
    }

    fn validate_extra_args(&self, extra_args: &[String]) -> Result<(), AgentError> {
        reject_access_flags(
            ProviderId::Aider,
            extra_args,
            AIDER_ACCESS_LONG_FLAGS,
            AIDER_ACCESS_SHORT_FLAGS,
        )
    }

    fn min_version(&self) -> &'static str {
        "0.1.0"
    }

    fn build_invocation(&self, ctx: &InvocationContext<'_>) -> Result<Invocation, AgentError> {
        self.validate_extra_args(ctx.extra_args)?;
        let mut args: Vec<String> = vec!["--no-auto-commits".into(), "--no-pretty".into()];
        match ctx.access {
            AccessMode::ReadOnly => {
                args.push("--chat-mode".into());
                args.push("ask".into());
            }
            AccessMode::WorkspaceWrite | AccessMode::FullAccess => {
                args.push("--chat-mode".into());
                args.push("code".into());
                args.push("--yes-always".into());
            }
        }
        if let Some(model) = ctx.model.map(str::trim).filter(|m| !m.is_empty()) {
            args.push("--model".into());
            args.push(model.to_string());
        }
        args.extend(ctx.extra_args.iter().cloned());
        args.push("--message".into());
        args.push(ctx.prompt.to_string());

        Ok(Invocation {
            args,
            stdin: None,
            extra_env: Vec::new(),
        })
    }

    fn output_parser(&self) -> Box<dyn OutputParser> {
        Box::new(AiderParser)
    }
}

/// Parser for Aider `--message` output (plain text or optional JSON wrapper).
#[derive(Debug, Default)]
pub struct AiderParser;

#[cfg(test)]
impl AiderParser {
    fn finish_outcome(self, exit_code: Option<i32>, stdout_raw: &str) -> ParseOutcome {
        OutputParser::finish(Box::new(self), exit_code, stdout_raw)
    }
}

impl OutputParser for AiderParser {
    fn feed_line(&mut self, _line: &str) -> Vec<AgentEvent> {
        Vec::new()
    }

    fn finish(self: Box<Self>, _exit_code: Option<i32>, stdout_raw: &str) -> ParseOutcome {
        let trimmed = stdout_raw.trim();
        if trimmed.is_empty() {
            return ParseOutcome::default();
        }
        if let Some(value) = parse_json_document(trimmed) {
            let error = value.get("error").and_then(extract_error);
            let result_text = value
                .get("result")
                .or_else(|| value.get("response"))
                .and_then(Value::as_str)
                .and_then(clean_text);
            let final_text = if error.is_some() { None } else { result_text };
            let usage = aider_usage(&value);
            return ParseOutcome {
                final_text,
                error,
                usage,
                saw_structured: true,
                invalid: None,
            };
        }

        ParseOutcome {
            final_text: clean_text(trimmed),
            error: None,
            usage: None,
            saw_structured: true,
            invalid: None,
        }
    }
}

fn aider_usage(root: &Value) -> Option<Usage> {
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
        AiderAdapter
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
    fn builds_headless_message_command_for_all_access_modes() {
        let ro = invocation(
            AccessMode::ReadOnly,
            Some("anthropic/claude-sonnet-4-6"),
            &[],
            "explain",
        );
        assert_eq!(
            ro.args,
            [
                "--no-auto-commits",
                "--no-pretty",
                "--chat-mode",
                "ask",
                "--model",
                "anthropic/claude-sonnet-4-6",
                "--message",
                "explain"
            ]
        );
        let ww = invocation(AccessMode::WorkspaceWrite, None, &[], "edit");
        assert!(ww.args.windows(2).any(|p| p == ["--chat-mode", "code"]));
        assert!(ww.args.contains(&"--yes-always".to_string()));
    }

    #[test]
    fn rejects_access_escalation_flags_in_extra_args() {
        for flag in ["--chat-mode=code", "--yes", "--yes-always", "-y"] {
            let err = AiderAdapter
                .validate_extra_args(&[flag.to_string()])
                .unwrap_err()
                .to_string();
            assert!(err.contains("access mode"), "{flag}: {err}");
        }
    }

    #[test]
    fn parses_plain_text_and_json_responses() {
        let plain = AiderParser.finish_outcome(Some(0), "Added docstrings cleanly.\n");
        assert_eq!(
            plain.final_text.as_deref(),
            Some("Added docstrings cleanly.")
        );
        assert!(plain.saw_structured);

        let json_out = AiderParser.finish_outcome(
            Some(0),
            r#"{"result":"Done","usage":{"prompt_tokens":30,"completion_tokens":10}}"#,
        );
        assert_eq!(json_out.final_text.as_deref(), Some("Done"));
        assert_eq!(json_out.usage.unwrap().total_tokens, Some(40));
    }
}
