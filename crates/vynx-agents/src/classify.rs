use vynx_core::FailureKind;

/// Recognize a typical failure cause from error text and stderr.
///
/// This is a heuristic to give the user a hint, not a source of truth about quotas:
/// VYNX does not know remaining limits and does not try to bypass provider restrictions.
/// Returns the failure kind and guidance on what to do.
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
            "It looks like the provider quota was exhausted or rate limiting was triggered. VYNX does not bypass limits: check your remaining quota and reset time in your provider account, or try again later.",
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
            "It looks like the agent is not authenticated. VYNX does not store logins or tokens — sign in through the official CLI.",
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
            "It looks like the agent could not find the required command. Check that project tools are installed and available in PATH.",
        ));
    }

    if has(&["timed out", "timeout", "deadline exceeded"]) {
        return Some((
            FailureKind::Timeout,
            "It looks like the operation timed out. You can retry the run or simplify the task.",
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
                classify_failure(text).unwrap_or_else(|| panic!("not recognized: {text}"));
            assert_eq!(kind, FailureKind::Quota, "{text}");
            assert!(hint.contains("does not bypass limits"));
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
