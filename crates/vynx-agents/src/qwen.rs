use serde_json::Value;
use vynx_core::{AccessMode, ProviderId, Usage};

use crate::adapter::{
    AgentAdapter, AgentError, Invocation, InvocationContext, reject_access_flags,
};
use crate::antigravity::parse_json_document;
use crate::parser::{AgentEvent, OutputParser, ParseOutcome, clean_text, extract_error, json_u64};

/// Qwen Code CLI flags that alter approval mode, tool permissions, or sandbox.
const QWEN_ACCESS_LONG_FLAGS: &[&str] = &[
    "--approval-mode",
    "--yolo",
    "--sandbox",
    "--allowed-tools",
    "--allowedTools",
];
const QWEN_ACCESS_SHORT_FLAGS: &[&str] = &["-y"];

/// Adapter for Alibaba Qwen Code CLI (`qwen`, `@qwen-code/qwen-code`).
///
/// Headless invocation:
/// `qwen --output-format json [--approval-mode plan | --approval-mode auto-edit | --yolo] [--model <m>] [extra] -p <task>`
pub struct QwenAdapter;

impl AgentAdapter for QwenAdapter {
    fn provider(&self) -> ProviderId {
        ProviderId::Qwen
    }

    fn default_program(&self) -> &'static str {
        "qwen"
    }

    fn login_hint(&self) -> &'static str {
        "run `qwen` in your terminal to sign in with Qwen OAuth or configure OPENAI_API_KEY / DASHSCOPE_API_KEY"
    }

    fn validate_extra_args(&self, extra_args: &[String]) -> Result<(), AgentError> {
        reject_access_flags(
            ProviderId::Qwen,
            extra_args,
            QWEN_ACCESS_LONG_FLAGS,
            QWEN_ACCESS_SHORT_FLAGS,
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
                args.push("--approval-mode".into());
                args.push("plan".into());
            }
            AccessMode::WorkspaceWrite => {
                args.push("--approval-mode".into());
                args.push("auto-edit".into());
            }
            AccessMode::FullAccess => {
                args.push("--yolo".into());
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
        Box::new(QwenParser)
    }
}

/// Parser for Qwen Code CLI `--output-format json` responses.
#[derive(Debug, Default)]
pub struct QwenParser;

#[cfg(test)]
impl QwenParser {
    fn finish_outcome(self, exit_code: Option<i32>, stdout_raw: &str) -> ParseOutcome {
        OutputParser::finish(Box::new(self), exit_code, stdout_raw)
    }
}

impl OutputParser for QwenParser {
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
                "invalid JSON in Qwen Code output: response is truncated or not a JSON object"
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
            .and_then(Value::as_str)
            .and_then(clean_text);
        let mut error = value.get("error").and_then(extract_error);
        if error.is_none() && is_error {
            error = result_text
                .clone()
                .or_else(|| Some("Qwen Code CLI reported an error".to_string()));
        }
        let final_text = if error.is_some() { None } else { result_text };
        let usage = qwen_usage(&value);
        let invalid = (error.is_none() && final_text.is_none())
            .then(|| "Qwen Code JSON response is missing a non-empty response field".to_string());

        ParseOutcome {
            final_text,
            error,
            usage,
            saw_structured: true,
            invalid,
        }
    }
}

fn qwen_usage(root: &Value) -> Option<Usage> {
    if let Some(usage) = root.get("usage") {
        let input_tokens = usage
            .get("input_tokens")
            .or_else(|| usage.get("prompt_tokens"))
            .and_then(json_u64);
        let output_tokens = usage
            .get("output_tokens")
            .or_else(|| usage.get("completion_tokens"))
            .and_then(json_u64);
        let cached_input_tokens = usage
            .get("cached_input_tokens")
            .or_else(|| usage.get("cache_read_input_tokens"))
            .and_then(json_u64);
        let total_tokens = usage.get("total_tokens").and_then(json_u64).or_else(|| {
            match (input_tokens, output_tokens) {
                (Some(i), Some(o)) => Some(i.saturating_add(o)),
                _ => None,
            }
        });
        let cost_usd = root
            .get("total_cost_usd")
            .or_else(|| root.get("cost_usd"))
            .and_then(Value::as_f64)
            .filter(|c| c.is_finite() && *c >= 0.0);
        if let Some(u) = (Usage {
            input_tokens,
            output_tokens,
            total_tokens,
            cached_input_tokens,
            cost_usd,
        })
        .into_option()
        {
            return Some(u);
        }
    }

    // Qwen Code also reports token stats under `stats.models.<model>.tokens`.
    let models = root
        .get("stats")
        .and_then(|s| s.get("models"))
        .and_then(Value::as_object)?;
    let mut input: u64 = 0;
    let mut output: u64 = 0;
    let mut cached: u64 = 0;
    let mut total: u64 = 0;
    let mut any = false;
    for model_stats in models.values() {
        let Some(tokens) = model_stats.get("tokens") else {
            continue;
        };
        if let Some(v) = tokens
            .get("prompt")
            .or_else(|| tokens.get("input"))
            .and_then(json_u64)
        {
            input = input.saturating_add(v);
            any = true;
        }
        if let Some(v) = tokens
            .get("candidates")
            .or_else(|| tokens.get("output"))
            .and_then(json_u64)
        {
            output = output.saturating_add(v);
            any = true;
        }
        if let Some(v) = tokens.get("cached").and_then(json_u64) {
            cached = cached.saturating_add(v);
            any = true;
        }
        if let Some(v) = tokens.get("total").and_then(json_u64) {
            total = total.saturating_add(v);
            any = true;
        }
    }
    if !any {
        return None;
    }
    Usage {
        input_tokens: (input > 0).then_some(input),
        output_tokens: (output > 0).then_some(output),
        total_tokens: if total > 0 {
            Some(total)
        } else {
            Some(input.saturating_add(output))
        },
        cached_input_tokens: (cached > 0).then_some(cached),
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
        QwenAdapter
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
        let ro = invocation(AccessMode::ReadOnly, Some("qwen3-coder-plus"), &[], "plan");
        assert_eq!(
            ro.args,
            [
                "--output-format",
                "json",
                "--approval-mode",
                "plan",
                "--model",
                "qwen3-coder-plus",
                "-p",
                "plan"
            ]
        );
        let ww = invocation(AccessMode::WorkspaceWrite, None, &[], "edit");
        assert!(
            ww.args
                .windows(2)
                .any(|p| p == ["--approval-mode", "auto-edit"])
        );
        let fa = invocation(AccessMode::FullAccess, None, &[], "run");
        assert!(fa.args.contains(&"--yolo".to_string()));
    }

    #[test]
    fn rejects_access_escalation_flags_in_extra_args() {
        for flag in ["--approval-mode=yolo", "--yolo", "-y", "--sandbox"] {
            let err = QwenAdapter
                .validate_extra_args(&[flag.to_string()])
                .unwrap_err()
                .to_string();
            assert!(err.contains("access mode"), "{flag}: {err}");
        }
    }

    #[test]
    fn parses_stats_and_usage_and_errors() {
        let stdout = r#"{
            "response": "Qwen implemented the feature.",
            "stats": {
                "models": {
                    "qwen3-coder-plus": {
                        "tokens": { "prompt": 110, "candidates": 40, "cached": 10, "total": 150 }
                    }
                }
            }
        }"#;
        let outcome = QwenParser.finish_outcome(Some(0), stdout);
        assert_eq!(
            outcome.final_text.as_deref(),
            Some("Qwen implemented the feature.")
        );
        assert!(outcome.saw_structured);
        let usage = outcome.usage.unwrap();
        assert_eq!(usage.input_tokens, Some(110));
        assert_eq!(usage.output_tokens, Some(40));
        assert_eq!(usage.cached_input_tokens, Some(10));
        assert_eq!(usage.total_tokens, Some(150));

        let err_out = QwenParser.finish_outcome(Some(1), r#"{"error":{"message":"Quota hit"}}"#);
        assert_eq!(err_out.error.as_deref(), Some("Quota hit"));
    }
}
