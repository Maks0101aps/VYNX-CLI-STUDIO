use serde::{Deserialize, Serialize};
use serde_json::Value;
use vynx_core::Usage;

/// Normalized agent progress event.
///
/// Providers report progress differently (Codex and OpenCode JSONL events,
/// Antigravity stderr), while VYNX consumes a single unified event stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentEvent {
    /// Progress milestone: command, tool call, modified files, etc.
    Progress { message: String },
    /// Error or warning from the agent (not always fatal).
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

/// Outcome of parsing a single agent run's output.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParseOutcome {
    /// Final text response from the agent, if extracted.
    pub final_text: Option<String>,
    /// Error reported by the agent itself in structured output.
    pub error: Option<String>,
    /// Tokens/cost if returned by the CLI. VYNX never estimates them.
    pub usage: Option<Usage>,
    /// Whether structured output (JSON/JSONL) was observed.
    pub saw_structured: bool,
    /// Reason the structured response is malformed or incomplete: broken JSON,
    /// missing required response field. In strict mode, such a step gets
    /// `FailureKind::InvalidResponse`.
    pub invalid: Option<String>,
}

/// Streaming parser for agent stdout: lines are fed as they arrive.
pub trait OutputParser: Send {
    /// Process the next stdout line (without the trailing newline).
    fn feed_line(&mut self, line: &str) -> Vec<AgentEvent>;

    /// Finalize parsing after the process has exited.
    fn finish(self: Box<Self>, exit_code: Option<i32>, stdout_raw: &str) -> ParseOutcome;
}

/// Parse a line as a JSON object. Non-JSON lines (logs, banners) are ignored.
pub fn parse_json_line(line: &str) -> Option<Value> {
    let trimmed = line.trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    serde_json::from_str::<Value>(trimmed)
        .ok()
        .filter(Value::is_object)
}

/// Non-empty trimmed text or `None`.
pub fn clean_text(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Number from JSON: supports numbers and numeric strings.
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

/// Value of an event's `error` field: string or object with `message`/`type`/`code`.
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

/// Error from a top-level event: `error` (object/string) or `message`.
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

/// Collapse whitespace and truncate a string to `max_chars` characters.
pub fn shorten(text: &str, max_chars: usize) -> String {
    let single = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = single.chars().count();
    if count <= max_chars {
        return single;
    }
    let head: String = single.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{head}…")
}

/// Strip ANSI escape sequences (colors, terminal titles) from a string.
pub fn strip_ansi(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            match chars.peek().copied() {
                // CSI: ESC [ ... final byte in range @..~
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                // OSC: ESC ] ... BEL or ESC \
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

/// Add two optional numbers (for summing tokens across steps).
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
        let colored = "\u{1b}[31mError\u{1b}[0m: test";
        assert_eq!(strip_ansi(colored), "Error: test");
        let title = "\u{1b}]0;title\u{07}text";
        assert_eq!(strip_ansi(title), "text");
        let osc_st = "\u{1b}]8;;https://example.com\u{1b}\\link\u{1b}]8;;\u{1b}\\";
        assert_eq!(strip_ansi(osc_st), "link");
    }

    #[test]
    fn shorten_collapses_whitespace_and_limits_chars() {
        assert_eq!(shorten("  a\n  b  ", 20), "a b");
        let text = "é".repeat(20);
        let shortened = shorten(&text, 10);
        assert_eq!(shortened.chars().count(), 10);
        assert!(shortened.ends_with('…'));
    }

    #[test]
    fn parse_json_line_ignores_non_json_and_non_objects() {
        assert!(parse_json_line("plain line").is_none());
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
