use serde_json::Value;
use vynx_core::{AccessMode, ProviderId, Usage};

use crate::adapter::{
    AgentAdapter, AgentError, Invocation, InvocationContext, reject_access_flags,
};
use crate::parser::{
    AgentEvent, OutputParser, ParseOutcome, add_opt, clean_text, extract_error, json_u64,
};

/// Флаги Gemini, которые меняют режим подтверждений, набор инструментов
/// или доступные каталоги.
const GEMINI_ACCESS_LONG_FLAGS: &[&str] = &[
    "--approval-mode",
    "--yolo",
    "--allowed-tools",
    "--include-directories",
];
const GEMINI_ACCESS_SHORT_FLAGS: &[&str] = &["-y"];

/// Адаптер Google Gemini CLI.
///
/// Запуск: `gemini --output-format=json --approval-mode=<режим> [--model=<м>] [extra] --prompt=<задача>`
/// Промпт передаётся одним аргументом `--prompt=...`, поэтому его текст не
/// может быть разобран как отдельный флаг. Ответ — один JSON-объект с полями
/// `response`, `stats` и (при ошибке) `error`.
pub struct GeminiAdapter;

impl AgentAdapter for GeminiAdapter {
    fn provider(&self) -> ProviderId {
        ProviderId::Gemini
    }

    fn default_program(&self) -> &'static str {
        "gemini"
    }

    fn login_hint(&self) -> &'static str {
        "запустите `gemini` в терминале и войдите через аккаунт Google (в том числе Google AI Pro/Ultra)"
    }

    fn validate_extra_args(&self, extra_args: &[String]) -> Result<(), AgentError> {
        reject_access_flags(
            ProviderId::Gemini,
            extra_args,
            GEMINI_ACCESS_LONG_FLAGS,
            GEMINI_ACCESS_SHORT_FLAGS,
        )
    }

    fn build_invocation(&self, ctx: &InvocationContext<'_>) -> Result<Invocation, AgentError> {
        self.validate_extra_args(ctx.extra_args)?;
        let mut args: Vec<String> = vec![
            "--output-format=json".into(),
            format!("--approval-mode={}", approval_mode_for(ctx.access)),
        ];
        if let Some(model) = ctx.model.map(str::trim).filter(|model| !model.is_empty()) {
            args.push(format!("--model={model}"));
        }
        args.extend(ctx.extra_args.iter().cloned());
        // Промпт всегда последним аргументом и всегда одним токеном.
        args.push(format!("--prompt={}", ctx.prompt));

        Ok(Invocation {
            args,
            stdin: None,
            extra_env: Vec::new(),
        })
    }

    fn output_parser(&self) -> Box<dyn OutputParser> {
        Box::new(GeminiParser)
    }
}

/// Режим подтверждений Gemini CLI для режима доступа VYNX.
///
/// `plan` — только чтение и планирование, `auto_edit` — автоматически
/// разрешены правки файлов, `yolo` — все действия без подтверждений.
pub fn approval_mode_for(access: AccessMode) -> &'static str {
    match access {
        AccessMode::ReadOnly => "plan",
        AccessMode::WorkspaceWrite => "auto_edit",
        AccessMode::FullAccess => "yolo",
    }
}

/// Разбор одиночного JSON-ответа Gemini. Строки stdout не буферизуются:
/// адаптер разбирает итоговый `stdout_raw` целиком в `finish`.
#[derive(Debug, Default)]
pub struct GeminiParser;

#[cfg(test)]
impl GeminiParser {
    fn finish_outcome(self, exit_code: Option<i32>, stdout_raw: &str) -> ParseOutcome {
        OutputParser::finish(Box::new(self), exit_code, stdout_raw)
    }
}

impl OutputParser for GeminiParser {
    fn feed_line(&mut self, _line: &str) -> Vec<AgentEvent> {
        // Прогресс Gemini пишет в stderr; его показывает раннер процесса.
        Vec::new()
    }

    fn finish(self: Box<Self>, _exit_code: Option<i32>, stdout_raw: &str) -> ParseOutcome {
        let trimmed = stdout_raw.trim();
        if trimmed.is_empty() {
            return ParseOutcome::default();
        }
        let Some(value) = parse_json_document(trimmed) else {
            // Не JSON-объект. Если вывод хотя бы похож на JSON (строка
            // начинается с `{`), это битый/обрезанный ответ; иначе — обычный
            // текст, который в строгом режиме не принимается за ответ.
            let invalid = looks_like_json(trimmed).then(|| {
                "некорректный JSON в выводе Gemini: ответ обрезан или не является JSON-объектом"
                    .to_string()
            });
            return ParseOutcome {
                invalid,
                ..ParseOutcome::default()
            };
        };

        let error = value.get("error").and_then(extract_error);
        let final_text = value
            .get("response")
            .and_then(Value::as_str)
            .and_then(clean_text);
        let usage = value.get("stats").and_then(gemini_usage);
        let invalid = (error.is_none() && final_text.is_none())
            .then(|| "в JSON-ответе Gemini отсутствует непустое поле response".to_string());

        ParseOutcome {
            final_text,
            error,
            usage,
            saw_structured: true,
            invalid,
        }
    }
}

/// Есть ли в выводе строка, начинающаяся как JSON-объект/массив.
fn looks_like_json(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim_start();
        trimmed.starts_with('{') || trimmed.starts_with('[')
    })
}

/// Найти JSON-объект в выводе: целиком или начиная со строки, которая
/// начинается с `{` (на случай предупреждений перед JSON).
fn parse_json_document(text: &str) -> Option<Value> {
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

/// Использование токенов из `stats` Gemini: поддерживает форму с `models`
/// (сумма по моделям) и плоские поля `input_tokens` / `output_tokens`.
fn gemini_usage(stats: &Value) -> Option<Usage> {
    let mut sum = Usage::default();
    let mut found = false;

    if let Some(models) = stats.get("models").and_then(Value::as_object) {
        for model in models.values() {
            if let Some(tokens) = model.get("tokens").and_then(usage_from_tokens) {
                add_usage(&mut sum, &tokens);
                found = true;
            }
        }
    }
    if !found && let Some(tokens) = stats.get("tokens").and_then(usage_from_tokens) {
        sum = tokens;
        found = true;
    }
    if !found {
        return Usage {
            input_tokens: stats
                .get("input_tokens")
                .or_else(|| stats.get("prompt_tokens"))
                .and_then(json_u64),
            output_tokens: stats
                .get("output_tokens")
                .or_else(|| stats.get("candidates_tokens"))
                .and_then(json_u64),
            total_tokens: stats.get("total_tokens").and_then(json_u64),
            cached_input_tokens: stats
                .get("cached_input_tokens")
                .or_else(|| stats.get("cached"))
                .and_then(json_u64),
            cost_usd: None,
        }
        .into_option();
    }

    if sum.total_tokens.is_none()
        && let (Some(input), Some(output)) = (sum.input_tokens, sum.output_tokens)
    {
        sum.total_tokens = Some(input.saturating_add(output));
    }
    sum.into_option()
}

fn usage_from_tokens(tokens: &Value) -> Option<Usage> {
    let input_tokens = tokens
        .get("input")
        .or_else(|| tokens.get("prompt"))
        .or_else(|| tokens.get("input_tokens"))
        .and_then(json_u64);
    let output_tokens = tokens
        .get("candidates")
        .or_else(|| tokens.get("output"))
        .or_else(|| tokens.get("output_tokens"))
        .and_then(json_u64);
    let cached_input_tokens = tokens
        .get("cached")
        .or_else(|| tokens.get("cached_input_tokens"))
        .and_then(json_u64);
    let total_tokens = tokens
        .get("total")
        .or_else(|| tokens.get("total_tokens"))
        .and_then(json_u64);
    Usage {
        input_tokens,
        output_tokens,
        total_tokens,
        cached_input_tokens,
        cost_usd: None,
    }
    .into_option()
}

fn add_usage(sum: &mut Usage, item: &Usage) {
    add_opt(&mut sum.input_tokens, item.input_tokens);
    add_opt(&mut sum.output_tokens, item.output_tokens);
    add_opt(&mut sum.total_tokens, item.total_tokens);
    add_opt(&mut sum.cached_input_tokens, item.cached_input_tokens);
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
        GeminiAdapter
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
    fn builds_json_command_with_prompt_as_single_argument() {
        let inv = invocation(
            AccessMode::WorkspaceWrite,
            Some("gemini-2.5-pro"),
            &[],
            "изучи проект",
        );
        assert_eq!(
            inv.args,
            [
                "--output-format=json",
                "--approval-mode=auto_edit",
                "--model=gemini-2.5-pro",
                "--prompt=изучи проект"
            ]
        );
        assert!(inv.stdin.is_none());
    }

    #[test]
    fn access_modes_map_to_gemini_approval_modes() {
        assert_eq!(approval_mode_for(AccessMode::ReadOnly), "plan");
        assert_eq!(approval_mode_for(AccessMode::WorkspaceWrite), "auto_edit");
        assert_eq!(approval_mode_for(AccessMode::FullAccess), "yolo");
    }

    #[test]
    fn prompt_that_looks_like_flag_stays_inside_prompt_value() {
        let evil = "--yolo --output-format=text";
        let inv = invocation(AccessMode::ReadOnly, None, &[], evil);
        assert_eq!(inv.args.last().unwrap(), &format!("--prompt={evil}"));
        assert!(!inv.args.iter().any(|arg| arg == "--yolo"));
        assert!(!inv.args.iter().any(|arg| arg == "--output-format=text"));
    }

    #[test]
    fn extra_args_come_before_prompt() {
        let extra = vec!["--sandbox".to_string(), "--debug".to_string()];
        let inv = invocation(AccessMode::ReadOnly, None, &extra, "задача");
        let prompt_pos = inv
            .args
            .iter()
            .position(|a| a.starts_with("--prompt="))
            .unwrap();
        assert_eq!(prompt_pos, inv.args.len() - 1);
        let sandbox_pos = inv.args.iter().position(|a| a == "--sandbox").unwrap();
        assert!(sandbox_pos < prompt_pos);
    }

    #[test]
    fn parses_json_response_and_stats() {
        let stdout = r#"{
            "session_id": "s1",
            "response": "  План: сделать шаг A.  ",
            "stats": {
                "models": {
                    "gemini-2.5-pro": {
                        "tokens": {"input": 100, "candidates": 30, "total": 135, "cached": 20, "thoughts": 5}
                    },
                    "gemini-2.5-flash": {
                        "tokens": {"input": 10, "candidates": 5, "total": 15}
                    }
                }
            }
        }"#;
        let outcome = GeminiParser.finish_outcome(Some(0), stdout);
        assert_eq!(outcome.final_text.as_deref(), Some("План: сделать шаг A."));
        assert!(outcome.error.is_none());
        assert!(outcome.saw_structured);
        let usage = outcome.usage.unwrap();
        assert_eq!(usage.input_tokens, Some(110));
        assert_eq!(usage.output_tokens, Some(35));
        assert_eq!(usage.total_tokens, Some(150));
        assert_eq!(usage.cached_input_tokens, Some(20));
    }

    #[test]
    fn parses_error_object_and_flat_stats() {
        let stdout = r#"{
            "response": "",
            "error": {"type": "ApiError", "message": "Quota exceeded"},
            "stats": {"input_tokens": 5, "output_tokens": 2, "total_tokens": 7, "cached_input_tokens": 1}
        }"#;
        let outcome = GeminiParser.finish_outcome(Some(1), stdout);
        assert_eq!(outcome.error.as_deref(), Some("ApiError: Quota exceeded"));
        assert!(outcome.final_text.is_none());
        let usage = outcome.usage.unwrap();
        assert_eq!(usage.input_tokens, Some(5));
        assert_eq!(usage.total_tokens, Some(7));
        assert_eq!(usage.cached_input_tokens, Some(1));
    }

    #[test]
    fn warning_lines_before_json_are_tolerated() {
        let stdout = "Loaded cached credentials.\n{\"response\":\"Готово\",\"stats\":{}}\n";
        let outcome = GeminiParser.finish_outcome(Some(0), stdout);
        assert_eq!(outcome.final_text.as_deref(), Some("Готово"));
        assert!(outcome.saw_structured);
        assert!(outcome.usage.is_none());
    }

    #[test]
    fn extra_args_cannot_override_approval_mode_or_tools() {
        let forbidden: &[&[&str]] = &[
            &["--approval-mode=yolo"],
            &["--approval-mode", "yolo"],
            &["--yolo"],
            &["--yolo=true"],
            &["-y"],
            &["-yolo"],
            &["--allowed-tools=run_shell_command"],
            &["--allowed-tools", "write_file"],
            &["--include-directories", ".."],
            &["--include-directories=.."],
        ];
        for args in forbidden {
            let extra: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
            let err = GeminiAdapter
                .validate_extra_args(&extra)
                .unwrap_err()
                .to_string();
            assert!(err.contains("режим доступа"), "{args:?}: {err}");
            let result = GeminiAdapter.build_invocation(&InvocationContext {
                project: std::path::Path::new("."),
                prompt: "задача",
                access: AccessMode::ReadOnly,
                model: None,
                extra_args: &extra,
            });
            assert!(result.is_err(), "{args:?}");
        }

        let allowed: Vec<String> = ["--debug"].into_iter().map(str::to_string).collect();
        assert!(GeminiAdapter.validate_extra_args(&allowed).is_ok());
        let inv = invocation(AccessMode::ReadOnly, None, &allowed, "задача");
        assert!(inv.args.contains(&"--debug".to_string()));
        assert!(inv.args.contains(&"--approval-mode=plan".to_string()));
    }

    #[test]
    fn plain_text_output_is_not_structured_and_left_to_runner() {
        let outcome = GeminiParser.finish_outcome(Some(0), "просто текст ответа\n");
        assert!(!outcome.saw_structured);
        assert!(outcome.final_text.is_none());
        assert!(outcome.error.is_none());
        assert!(outcome.invalid.is_none());
    }

    #[test]
    fn empty_output_is_empty_outcome() {
        let outcome = GeminiParser.finish_outcome(Some(0), "   \n");
        assert_eq!(outcome, ParseOutcome::default());
    }

    #[test]
    fn malformed_json_marks_response_invalid() {
        let outcome = GeminiParser.finish_outcome(Some(0), "{\"response\": \"обрезано\"");
        assert!(!outcome.saw_structured);
        assert!(outcome.final_text.is_none());
        let invalid = outcome.invalid.expect("битый JSON должен пометить ответ");
        assert!(invalid.contains("некорректный JSON"), "{invalid}");
    }

    #[test]
    fn missing_response_field_is_invalid() {
        let outcome = GeminiParser.finish_outcome(Some(0), r#"{"session_id":"s1","stats":{}}"#);
        assert!(outcome.saw_structured);
        assert!(outcome.final_text.is_none());
        assert!(outcome.error.is_none());
        let invalid = outcome.invalid.expect("нет response — ответ неполный");
        assert!(invalid.contains("response"), "{invalid}");
    }

    #[test]
    fn empty_response_field_is_invalid() {
        let outcome =
            GeminiParser.finish_outcome(Some(0), r#"{"session_id":"s1","response":"   "}"#);
        assert!(outcome.final_text.is_none());
        assert!(outcome.invalid.is_some());
    }

    #[test]
    fn error_response_is_not_marked_invalid() {
        let stdout = r#"{"response":"","error":{"message":"Quota exceeded"},"stats":{}}"#;
        let outcome = GeminiParser.finish_outcome(Some(1), stdout);
        assert!(outcome.error.is_some());
        assert!(outcome.invalid.is_none());
    }
}
