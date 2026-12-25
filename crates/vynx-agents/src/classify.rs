use vynx_core::FailureKind;

/// Распознать типовую причину сбоя по тексту ошибки и stderr.
///
/// Это эвристика для подсказки пользователю, а не источник фактов о квотах:
/// VYNX не знает остаток лимитов и не пытается обойти ограничения провайдера.
/// Возвращает вид сбоя и пояснение, что делать.
pub fn classify_failure(text: &str) -> Option<(FailureKind, &'static str)> {
    let lower = text.to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|needle| lower.contains(needle));

    if has(&[
        "rate limit",
        "rate_limit",
        "ratelimit",
        "too many requests",
        "status 429",
        "http 429",
        "error 429",
        "quota",
        "usage limit",
        "limit reached",
        "limit exceeded",
        "insufficient_quota",
        "resource_exhausted",
        "exceeded your current quota",
        "resets at",
        "weekly limit",
        "monthly limit",
    ]) {
        return Some((
            FailureKind::Quota,
            "Похоже, у провайдера закончился лимит или сработало ограничение частоты запросов. VYNX не обходит лимиты: проверьте остаток квоты и время сброса в аккаунте провайдера или повторите позже.",
        ));
    }

    if has(&[
        "not logged in",
        "login required",
        "please log in",
        "please login",
        "not authenticated",
        "unauthenticated",
        "unauthorized",
        "authentication",
        "auth required",
        "invalid api key",
        "api key",
        "status 401",
        "http 401",
        "error 401",
        "status 403",
        "http 403",
        "error 403",
        "forbidden",
        "given the current authentication",
    ]) {
        return Some((
            FailureKind::Auth,
            "Похоже, агент не авторизован. VYNX не хранит логины и токены — войдите через официальный CLI.",
        ));
    }

    if has(&[
        "command not found",
        "not recognized as an internal or external command",
        "is not recognized as the name of a cmdlet",
        "no such file or directory",
        "enoent",
    ]) {
        return Some((
            FailureKind::CommandNotFound,
            "Похоже, агенту не удалось найти нужную команду. Проверьте, установлены ли инструменты проекта и доступны ли они в PATH.",
        ));
    }

    if has(&["timed out", "timeout", "deadline exceeded"]) {
        return Some((
            FailureKind::Timeout,
            "Похоже, операция не уложилась в отведённое время. Можно повторить запуск или упростить задачу.",
        ));
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_quota_messages() {
        for text in [
            "Error: 429 Too Many Requests",
            "You have exceeded your current quota",
            "usage limit reached, resets at 5pm",
            "RESOURCE_EXHAUSTED: rate_limit",
        ] {
            let (kind, hint) =
                classify_failure(text).unwrap_or_else(|| panic!("не распознано: {text}"));
            assert_eq!(kind, FailureKind::Quota, "{text}");
            assert!(hint.contains("не обходит лимиты"));
        }
    }

    #[test]
    fn recognizes_auth_messages() {
        for text in [
            "Not logged in. Please run codex login",
            "401 Unauthorized",
            "invalid api key provided",
            "Authentication failed",
        ] {
            assert_eq!(
                classify_failure(text).unwrap().0,
                FailureKind::Auth,
                "{text}"
            );
        }
    }

    #[test]
    fn recognizes_missing_command_and_timeout() {
        assert_eq!(
            classify_failure("'cargo' is not recognized as an internal or external command")
                .unwrap()
                .0,
            FailureKind::CommandNotFound
        );
        assert_eq!(
            classify_failure("request timed out").unwrap().0,
            FailureKind::Timeout
        );
    }

    #[test]
    fn ordinary_errors_are_not_misclassified() {
        assert!(classify_failure("test assertion failed: expected 2, got 3").is_none());
        assert!(classify_failure("").is_none());
    }
}
