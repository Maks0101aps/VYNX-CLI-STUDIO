use serde::{Deserialize, Serialize};
use serde_json::Value;
use vynx_core::Usage;

/// Нормализованное событие хода работы агента.
///
/// Провайдеры сообщают о ходе работы по-разному (JSONL-события Codex и
/// OpenCode, stderr Gemini), но интерфейс VYNX получает единый поток событий.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentEvent {
    /// Этап работы: команда, инструмент, изменённые файлы и т.п.
    Progress { message: String },
    /// Ошибка или предупреждение от агента (не всегда фатальна).
    Error { message: String },
}

impl AgentEvent {
    pub fn progress(message: impl Into<String>) -> Self {
        AgentEvent::Progress {
            message: message.into(),
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        AgentEvent::Error {
            message: message.into(),
        }
    }
}

/// Итог разбора вывода одного запуска агента.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParseOutcome {
    /// Итоговый текстовый ответ агента, если его удалось извлечь.
    pub final_text: Option<String>,
    /// Ошибка, о которой сообщил сам агент в структурированном выводе.
    pub error: Option<String>,
    /// Токены/стоимость, если CLI их вернул. VYNX ничего не досчитывает.
    pub usage: Option<Usage>,
    /// Был ли в выводе структурированный формат (JSON/JSONL).
    pub saw_structured: bool,
    /// Причина, по которой структурированный ответ некорректен или неполон:
    /// битый JSON, отсутствие обязательного поля ответа. В строгом режиме
    /// такой шаг получает `FailureKind::InvalidResponse`.
    pub invalid: Option<String>,
}

/// Потоковый разбор stdout агента: строки подаются по мере поступления.
pub trait OutputParser: Send {
    /// Обработать очередную строку stdout (без завершающего перевода строки).
    fn feed_line(&mut self, line: &str) -> Vec<AgentEvent>;

    /// Завершить разбор, когда процесс уже завершился.
    fn finish(self: Box<Self>, exit_code: Option<i32>, stdout_raw: &str) -> ParseOutcome;
}

/// Разобрать строку как JSON-объект. Не-JSON строки (логи, баннеры) игнорируются.
pub fn parse_json_line(line: &str) -> Option<Value> {
    let trimmed = line.trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    serde_json::from_str::<Value>(trimmed)
        .ok()
        .filter(Value::is_object)
}

/// Непустой обрезанный текст или `None`.
pub fn clean_text(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Число из JSON: поддерживает число и числовую строку.
pub fn json_u64(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| {
            value
                .as_str()
                .and_then(|text| text.trim().parse::<u64>().ok())
        })
        .or_else(|| {
            value
                .as_f64()
                .filter(|number| *number >= 0.0 && number.is_finite())
                .map(|number| number as u64)
        })
}

/// Значение поля `error` из события: строка или объект с `message`/`type`/`code`.
pub fn extract_error(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => clean_text(text),
        Value::Object(map) => {
            let message = map
                .get("message")
                .and_then(Value::as_str)
                .and_then(clean_text);
            let kind = map
                .get("type")
                .or_else(|| map.get("code"))
                .and_then(|kind| {
                    kind.as_str()
                        .map(|text| text.to_string())
                        .or_else(|| kind.as_i64().map(|number| number.to_string()))
                })
                .filter(|kind| !kind.trim().is_empty());
            match (kind, message) {
                (Some(kind), Some(message)) => {
                    if message.to_lowercase().contains(&kind.to_lowercase()) {
                        Some(message)
                    } else {
                        Some(format!("{kind}: {message}"))
                    }
                }
                (_, Some(message)) => Some(message),
                (Some(kind), None) => Some(kind),
                (None, None) => None,
            }
        }
        _ => None,
    }
}

/// Ошибка из события верхнего уровня: `error` (объект/строка) или `message`.
pub fn event_error(value: &Value) -> Option<String> {
    if let Some(error) = value.get("error")
        && let Some(message) = extract_error(error)
    {
        return Some(message);
    }
    value
        .get("message")
        .and_then(Value::as_str)
        .and_then(clean_text)
}

/// Схлопнуть пробелы и обрезать строку до `max_chars` символов.
pub fn shorten(text: &str, max_chars: usize) -> String {
    let single = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = single.chars().count();
    if count <= max_chars {
        return single;
    }
    let head: String = single.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{head}…")
}

/// Убрать ANSI-последовательности (цвета, заголовки терминала) из строки.
pub fn strip_ansi(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            match chars.peek().copied() {
                // CSI: ESC [ ... финальный байт в диапазоне @..~
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                // OSC: ESC ] ... BEL или ESC \
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\u{07}' {
                            break;
                        }
                        if next == '\u{1b}' {
                            if chars.peek() == Some(&'\\') {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
        } else if ch != '\r' {
            output.push(ch);
        }
    }
    output
}

/// Сложить два необязательных числа (для суммирования токенов по шагам).
pub(crate) fn add_opt(target: &mut Option<u64>, value: Option<u64>) {
    if let Some(value) = value {
        *target = Some(target.unwrap_or(0).saturating_add(value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_errors_from_shapes() {
        let value = serde_json::json!({"error": {"message": "boom"}});
        assert_eq!(event_error(&value).as_deref(), Some("boom"));

        let value = serde_json::json!({"error": {"type": "rate_limit", "message": "slow down"}});
        assert_eq!(
            event_error(&value).as_deref(),
            Some("rate_limit: slow down")
        );

        let value = serde_json::json!({"error": "plain failure"});
        assert_eq!(event_error(&value).as_deref(), Some("plain failure"));

        let value = serde_json::json!({"message": "top-level"});
        assert_eq!(event_error(&value).as_deref(), Some("top-level"));

        assert_eq!(extract_error(&Value::Null), None);
        assert_eq!(extract_error(&serde_json::json!({})), None);
    }

    #[test]
    fn strip_ansi_removes_colors_and_osc() {
        let colored = "\u{1b}[31mОшибка\u{1b}[0m: тест";
        assert_eq!(strip_ansi(colored), "Ошибка: тест");
        let title = "\u{1b}]0;заголовок\u{07}текст";
        assert_eq!(strip_ansi(title), "текст");
        let osc_st = "\u{1b}]8;;https://example.com\u{1b}\\ссылка\u{1b}]8;;\u{1b}\\";
        assert_eq!(strip_ansi(osc_st), "ссылка");
    }

    #[test]
    fn shorten_collapses_whitespace_and_limits_chars() {
        assert_eq!(shorten("  a\n  b  ", 20), "a b");
        let text = "я".repeat(20);
        let shortened = shorten(&text, 10);
        assert_eq!(shortened.chars().count(), 10);
        assert!(shortened.ends_with('…'));
    }

    #[test]
    fn parse_json_line_ignores_non_json_and_non_objects() {
        assert!(parse_json_line("обычная строка").is_none());
        assert!(parse_json_line("[1,2,3]").is_none());
        assert!(parse_json_line("{\"a\":1}").is_some());
        assert!(parse_json_line("  {\"a\":1}  ").is_some());
    }

    #[test]
    fn json_u64_accepts_numbers_and_strings() {
        assert_eq!(json_u64(&serde_json::json!(42)), Some(42));
        assert_eq!(json_u64(&serde_json::json!("17")), Some(17));
        assert_eq!(json_u64(&serde_json::json!(-1)), None);
        assert_eq!(json_u64(&serde_json::json!(null)), None);
    }
}
