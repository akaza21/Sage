//! The single table that turns `gh` exits and stderr into typed forge errors,
//! and the redaction every message passes before it is stored or shown.
//! Matching uses `gh`'s stable English output (`NO_COLOR=1`, no prompts).

use std::fmt;

/// Longest error text ever stored or shown.
pub const MAX_ERROR_BYTES: usize = 256;
/// How long a rate limit pauses a host when `gh` gives no reset time.
pub(crate) const DEFAULT_RATE_LIMIT_MS: i64 = 15 * 60 * 1000;

/// Why a forge call failed. Never carries a token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForgeError {
    GhMissing,
    NotAuthenticated,
    RateLimited {
        reset_at_ms: Option<i64>,
    },
    Offline,
    NotFound,
    NonGitHubRemote {
        host: String,
    },
    Timeout,
    /// Redacted, single-line, at most [`MAX_ERROR_BYTES`].
    Unknown(String),
}

impl fmt::Display for ForgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GhMissing => f.write_str("GitHub CLI (gh) is not installed"),
            Self::NotAuthenticated => {
                f.write_str("GitHub CLI is not signed in (run gh auth login)")
            }
            Self::RateLimited { .. } => f.write_str("GitHub rate limit reached"),
            Self::Offline => f.write_str("GitHub is unreachable (offline)"),
            Self::NotFound => f.write_str("Pull request not found or not accessible"),
            Self::NonGitHubRemote { host } => {
                write!(
                    f,
                    "PR status works for GitHub remotes; this remote is {host}"
                )
            }
            Self::Timeout => f.write_str("GitHub CLI timed out"),
            Self::Unknown(message) => write!(f, "GitHub CLI failed: {message}"),
        }
    }
}

impl std::error::Error for ForgeError {}

/// What Sage knows about one forge host, for the UI hint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ForgeStatus {
    /// Not probed yet.
    #[default]
    Unknown,
    Ready,
    GhMissing,
    NotAuthenticated,
    RateLimited {
        reset_at_ms: i64,
    },
    Offline,
    NonGitHubRemote,
}

impl ForgeStatus {
    /// The status a failure implies for its host, if any.
    pub(crate) fn from_error(error: &ForgeError, now_ms: i64) -> Option<Self> {
        Some(match error {
            ForgeError::GhMissing => Self::GhMissing,
            ForgeError::NotAuthenticated => Self::NotAuthenticated,
            ForgeError::RateLimited { reset_at_ms } => Self::RateLimited {
                reset_at_ms: reset_at_ms.unwrap_or(now_ms + DEFAULT_RATE_LIMIT_MS),
            },
            ForgeError::Offline => Self::Offline,
            ForgeError::NonGitHubRemote { .. } => Self::NonGitHubRemote,
            ForgeError::NotFound | ForgeError::Timeout | ForgeError::Unknown(_) => return None,
        })
    }
}

/// Pattern table: the first row whose needle appears (lowercased) wins.
const PATTERNS: &[(&str, Kind)] = &[
    ("secondary rate limit", Kind::RateLimited),
    ("rate limit exceeded", Kind::RateLimited),
    ("api rate limit", Kind::RateLimited),
    ("rate_limited", Kind::RateLimited),
    ("gh auth login", Kind::NotAuthenticated),
    ("not logged into", Kind::NotAuthenticated),
    ("authentication required", Kind::NotAuthenticated),
    ("bad credentials", Kind::NotAuthenticated),
    ("http 401", Kind::NotAuthenticated),
    ("could not resolve host", Kind::Offline),
    ("no such host", Kind::Offline),
    ("connection refused", Kind::Offline),
    ("network is unreachable", Kind::Offline),
    ("error connecting to", Kind::Offline),
    ("i/o timeout", Kind::Offline),
    ("tls handshake timeout", Kind::Offline),
    ("http 404", Kind::NotFound),
    ("could not resolve to a", Kind::NotFound),
    ("not_found", Kind::NotFound),
];

#[derive(Clone, Copy)]
enum Kind {
    RateLimited,
    NotAuthenticated,
    Offline,
    NotFound,
}

/// Classifies a failed `gh` run from its (already redacted) stderr.
pub(crate) fn classify_failure(stderr: &str) -> ForgeError {
    let lower = stderr.to_ascii_lowercase();
    for (needle, kind) in PATTERNS {
        if lower.contains(needle) {
            return match kind {
                Kind::RateLimited => ForgeError::RateLimited {
                    reset_at_ms: rate_limit_reset_ms(&lower),
                },
                Kind::NotAuthenticated => ForgeError::NotAuthenticated,
                Kind::Offline => ForgeError::Offline,
                Kind::NotFound => ForgeError::NotFound,
            };
        }
    }
    let line = stderr.lines().map(str::trim).find(|l| !l.is_empty());
    ForgeError::Unknown(bounded(line.unwrap_or("exited with an error")))
}

/// `x-ratelimit-reset: <epoch seconds>` when `gh` printed headers.
fn rate_limit_reset_ms(lower: &str) -> Option<i64> {
    let at = lower.find("x-ratelimit-reset")?;
    let digits: String = lower[at..]
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse::<i64>().ok().map(|secs| secs * 1000)
}

/// Replaces every known secret and anything shaped like a GitHub token,
/// whatever delimits it (`=`, `:`, `/`, quotes, whitespace).
pub(crate) fn redact(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_owned();
    for secret in secrets.iter().filter(|s| s.len() >= 8) {
        out = out.replace(secret.as_str(), "[redacted]");
    }
    const PREFIXES: [&str; 6] = ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"];
    let bytes = out.as_bytes();
    let mut result = String::with_capacity(out.len());
    let (mut copied, mut at) = (0, 0);
    while at < bytes.len() {
        let Some(prefix) = PREFIXES
            .iter()
            .find(|p| bytes[at..].starts_with(p.as_bytes()))
        else {
            at += 1;
            continue;
        };
        let body = bytes[at + prefix.len()..]
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_')
            .count();
        let end = at + prefix.len() + body;
        if end - at >= 20 {
            result.push_str(&out[copied..at]);
            result.push_str("[redacted]");
            copied = end;
        }
        at = end;
    }
    result.push_str(&out[copied..]);
    result
}

/// One line, at most [`MAX_ERROR_BYTES`], cut on a char boundary.
pub(crate) fn bounded(text: &str) -> String {
    let line: String = text.chars().filter(|c| !c.is_control()).collect();
    let mut end = line.len().min(MAX_ERROR_BYTES);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    line[..end].to_owned()
}
