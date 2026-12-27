use std::fmt;
use std::path::Path;

use thiserror::Error;
use vynx_core::{AccessMode, ProviderId};

use crate::parser::OutputParser;

/// CLI version in `major.minor.patch` format parsed from `--version` output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct CliVersion {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl CliVersion {
    /// Find the first `X.Y` or `X.Y.Z` version in the string.
    pub fn parse(text: &str) -> Option<Self> {
        fn take_number(bytes: &[u8], index: &mut usize) -> Option<u64> {
            let start = *index;
            while *index < bytes.len() && bytes[*index].is_ascii_digit() {
                *index += 1;
            }
            if start == *index {
                return None;
            }
            std::str::from_utf8(&bytes[start..*index])
                .ok()?
                .parse()
                .ok()
        }

        let bytes = text.as_bytes();
        let mut index = 0;
        while index < bytes.len() {
            if !bytes[index].is_ascii_digit() {
                index += 1;
                continue;
            }
            let mut cursor = index;
            let Some(major) = take_number(bytes, &mut cursor) else {
                index += 1;
                continue;
            };
            if bytes.get(cursor) == Some(&b'.') {
                cursor += 1;
                if let Some(minor) = take_number(bytes, &mut cursor) {
                    let mut patch = 0;
                    if bytes.get(cursor) == Some(&b'.') {
                        let mut after = cursor + 1;
                        if let Some(value) = take_number(bytes, &mut after) {
                            patch = value;
                        }
                    }
                    return Some(Self {
                        major,
                        minor,
                        patch,
                    });
                }
            }
            index = cursor.max(index + 1);
        }
        None
    }
}

impl fmt::Display for CliVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Compatibility check result for an installed CLI version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionCompatibility {
    /// Version was recognized and meets the minimum supported version.
    Supported { found: CliVersion },
    /// Version is below the minimum: the expected protocol may not be supported.
    TooOld {
        found: CliVersion,
        minimum: CliVersion,
    },
    /// No version was found in `--version` output: compatibility is unverified.
    Unknown { minimum: CliVersion },
}

/// Adapter or agent launch error.
#[derive(Debug, Error)]
pub enum AgentError {
    #[error("agent \"{provider}\" not found: {reason}")]
    NotFound {
        provider: ProviderId,
        reason: String,
    },

    #[error("failed to launch agent \"{provider}\" ({program}): {reason}")]
    Spawn {
        provider: ProviderId,
        program: String,
        reason: String,
    },

    #[error("adapter error for \"{provider}\": {reason}")]
    Adapter {
        provider: ProviderId,
        reason: String,
    },
}

/// Everything an adapter needs to build an agent command line.
#[derive(Debug, Clone, Copy)]
pub struct InvocationContext<'a> {
    /// Project directory; becomes the child process working directory.
    pub project: &'a Path,
    /// Task prompt. Passed via stdin or as a single argument value so it cannot
    /// be interpreted as a flag.
    pub prompt: &'a str,
    /// Access mode translated by the adapter into native CLI flags.
    pub access: AccessMode,
    /// Model from config or `--model`; `None` lets the CLI choose.
    pub model: Option<&'a str>,
    /// Extra arguments from config (trusted, user-supplied).
    pub extra_args: &'a [String],
}

/// Ready-to-run agent command line.
///
/// VYNX spawns the process directly with these arguments, without a shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    pub args: Vec<String>,
    /// Stdin payload; `None` closes stdin (`/dev/null`, `NUL`).
    pub stdin: Option<String>,
    pub extra_env: Vec<(String, String)>,
}

/// Adapter for a single official CLI.
///
/// An adapter does not store tokens or call provider APIs: it only knows which
/// flags to pass to the installed CLI and how to parse its output.
pub trait AgentAdapter: Send + Sync {
    fn provider(&self) -> ProviderId;

    /// Default command name searched in PATH.
    fn default_program(&self) -> &'static str;

    /// Guidance shown to the user for signing in through the official CLI.
    fn login_hint(&self) -> &'static str;

    /// Verify that extra arguments do not override the access mode (sandbox,
    /// approval-mode, agent, etc.). Adapters call this before building the
    /// command so `extra_args` cannot escalate access.
    fn validate_extra_args(&self, extra_args: &[String]) -> Result<(), AgentError> {
        let _ = extra_args;
        Ok(())
    }

    /// Minimum CLI version whose output protocol and flags this adapter supports.
    ///
    /// This is a conservative lower bound: older versions receive a clear
    /// compatibility error, while format mismatches in newer versions are caught
    /// by the strict parser (`InvalidResponse`).
    fn min_version(&self) -> &'static str {
        "0.1.0"
    }

    /// Check compatibility of the version reported by `--version`.
    fn check_version(&self, version_line: &str) -> VersionCompatibility {
        let Some(minimum) = CliVersion::parse(self.min_version()) else {
            return VersionCompatibility::Unknown {
                minimum: CliVersion {
                    major: 0,
                    minor: 0,
                    patch: 0,
                },
            };
        };
        match CliVersion::parse(version_line) {
            Some(found) if found < minimum => VersionCompatibility::TooOld { found, minimum },
            Some(found) => VersionCompatibility::Supported { found },
            None => VersionCompatibility::Unknown { minimum },
        }
    }

    fn build_invocation(&self, ctx: &InvocationContext<'_>) -> Result<Invocation, AgentError>;

    fn output_parser(&self) -> Box<dyn OutputParser>;
}

/// Reject extra arguments that alter the CLI access mode.
///
/// `long_flags` match either the exact name or `--flag=value`; `short_flags`
/// match either the exact name or any argument starting with the short flag
/// (e.g. `-sfoo`). Short flags must not match `--...`.
pub(crate) fn reject_access_flags(
    provider: ProviderId,
    extra_args: &[String],
    long_flags: &[&str],
    short_flags: &[&str],
) -> Result<(), AgentError> {
    for arg in extra_args {
        let is_long = long_flags.iter().any(|flag| {
            arg == flag
                || arg
                    .strip_prefix(flag)
                    .is_some_and(|rest| rest.starts_with('='))
        });
        let is_short = short_flags
            .iter()
            .any(|flag| arg == flag || (!arg.starts_with("--") && arg.starts_with(flag)));
        if is_long || is_short {
            return Err(AgentError::Adapter {
                provider,
                reason: format!(
                    "argument `{arg}` in extra_args overrides the access mode; VYNX controls access only via `--access` or the role's `access` field"
                ),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex::CodexAdapter;

    #[test]
    fn parses_cli_version_from_version_line() {
        assert_eq!(
            CliVersion::parse("codex-cli 0.50.0"),
            Some(CliVersion {
                major: 0,
                minor: 50,
                patch: 0
            })
        );
        assert_eq!(
            CliVersion::parse("agy 1.6.4"),
            Some(CliVersion {
                major: 1,
                minor: 6,
                patch: 4
            })
        );
        assert_eq!(
            CliVersion::parse("fake-agent 1.0.0"),
            Some(CliVersion {
                major: 1,
                minor: 0,
                patch: 0
            })
        );
        assert_eq!(
            CliVersion::parse("opencode 1.2"),
            Some(CliVersion {
                major: 1,
                minor: 2,
                patch: 0
            })
        );
        assert_eq!(CliVersion::parse("version unknown"), None);
        assert_eq!(CliVersion::parse("2026-12-25"), None);
        assert_eq!(
            CliVersion {
                major: 0,
                minor: 1,
                patch: 0
            }
            .to_string(),
            "0.1.0"
        );
    }

    #[test]
    fn check_version_reports_supported_too_old_and_unknown() {
        let adapter = CodexAdapter;
        assert_eq!(
            adapter.check_version("codex-cli 0.50.0"),
            VersionCompatibility::Supported {
                found: CliVersion {
                    major: 0,
                    minor: 50,
                    patch: 0
                }
            }
        );
        assert!(matches!(
            adapter.check_version("codex-cli 0.0.9"),
            VersionCompatibility::TooOld { .. }
        ));
        assert!(matches!(
            adapter.check_version("codex-cli (dev build)"),
            VersionCompatibility::Unknown { .. }
        ));
        assert_eq!(adapter.min_version(), "0.1.0");
    }
}
