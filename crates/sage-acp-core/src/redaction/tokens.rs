//! Credentials recognised by their shape alone, wherever they sit in a word,
//! such as inside a path.

use super::Mode;

pub(crate) const QUOTES: [char; 3] = ['"', '\'', '`'];

/// The span of a `user:password@host` path segment, as in `/srv/u:pw@db/x`.
/// Only a segment after a separator counts: a bare `12:00@noon` is prose.
pub(super) fn segment_userinfo(token: &str) -> Option<(usize, usize)> {
    let (first, path) = token.split_once(['/', '\\'])?;
    let mut start = first.len() + 1;
    for segment in path.split(['/', '\\']) {
        if let Some((userinfo, host)) = segment.split_once('@')
            && let Some((user, password)) = userinfo.split_once(':')
            && !user.is_empty()
            && !password.is_empty()
            && !host.is_empty()
            && !user.eq_ignore_ascii_case("mailto")
            && !is_digest(host)
        {
            return Some((start, start + userinfo.len()));
        }
        start += segment.len() + 1;
    }
    None
}

/// An image digest such as `sha256:…`, as in `nginx:1.25@sha256:…`.
fn is_digest(host: &str) -> bool {
    host.split_once(':').is_some_and(|(algorithm, hex)| {
        algorithm.starts_with("sha")
            && !hex.is_empty()
            && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

/// A provider token known by a literal prefix and at least `minimum`
/// following characters of its alphabet; only that minimum is ever scanned.
struct PrefixedToken {
    prefix: &'static [u8],
    minimum: usize,
    alphabet: fn(&u8) -> bool,
}

impl PrefixedToken {
    fn starts(&self, rest: &[u8]) -> bool {
        rest.strip_prefix(self.prefix)
            .and_then(|tail| tail.get(..self.minimum))
            .is_some_and(|tail| tail.iter().all(self.alphabet))
    }
}

const PREFIXED_TOKENS: &[PrefixedToken] = &[
    PrefixedToken {
        prefix: b"glpat-",
        minimum: 20,
        alphabet: is_base64url,
    },
    PrefixedToken {
        prefix: b"github_pat_",
        minimum: 22,
        alphabet: is_word,
    },
    PrefixedToken {
        prefix: b"AIza",
        minimum: 35,
        alphabet: is_base64url,
    },
    PrefixedToken {
        prefix: b"npm_",
        minimum: 36,
        alphabet: u8::is_ascii_alphanumeric,
    },
];

pub(super) fn is_base64url(byte: &u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
}

fn is_word(byte: &u8) -> bool {
    byte.is_ascii_alphanumeric() || *byte == b'_'
}

/// Finds JSON Web Tokens: a base64url `{"…` header, then a base64url `{"…`
/// payload. Every `eyJ` inside one base64url run shares that run's end, so
/// each run is measured once however many header starts it holds.
#[derive(Default)]
struct JwtScan {
    run_end: usize,
}

/// The base64url encoding of a JSON object's opening `{"`.
const JWT_SEGMENT_START: &[u8] = b"eyJ";
/// Base64url characters required after each segment start.
const JWT_SEGMENT_MINIMUM: usize = 7;

impl JwtScan {
    fn starts_at(&mut self, bytes: &[u8], index: usize) -> bool {
        if !bytes[index..].starts_with(JWT_SEGMENT_START) {
            return false;
        }
        if index >= self.run_end {
            let run = bytes[index..]
                .iter()
                .take_while(|byte| is_base64url(byte))
                .count();
            self.run_end = index + run;
        }
        let header = self.run_end - index - JWT_SEGMENT_START.len();
        header >= JWT_SEGMENT_MINIMUM
            && bytes[self.run_end..]
                .strip_prefix(b".")
                .and_then(|payload| payload.strip_prefix(JWT_SEGMENT_START))
                .and_then(|payload| payload.get(..JWT_SEGMENT_MINIMUM))
                .is_some_and(|payload| payload.iter().all(is_base64url))
    }
}

pub(crate) fn contains_token(value: &str) -> bool {
    if url_path_secret_span(value).is_some() {
        return true;
    }
    let bytes = value.as_bytes();
    let mut jwt = JwtScan::default();
    (0..bytes.len()).any(|index| {
        if index > 0 && bytes[index - 1].is_ascii_alphabetic() {
            return false;
        }
        let rest = &bytes[index..];
        if let Some(tail) = [b"AKIA", b"ASIA"]
            .into_iter()
            .find_map(|prefix| rest.strip_prefix(prefix))
        {
            return tail.get(..16).is_some_and(|key| {
                key.iter()
                    .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
            }) && !tail.get(16).is_some_and(u8::is_ascii_alphanumeric);
        }
        let starts = |prefix: &[u8]| {
            rest.get(..prefix.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
        };
        jwt.starts_at(bytes, index)
            || PREFIXED_TOKENS.iter().any(|token| token.starts(rest))
            || (starts(b"sk-") && has_key(&rest[3..]))
            || (starts(b"ghp_") && has_key(&rest[4..]))
            || (starts(b"xox")
                && rest.get(3).is_some_and(u8::is_ascii_alphabetic)
                && rest.get(4) == Some(&b'-')
                && has_key(&rest[5..]))
    })
}

fn has_key(tail: &[u8]) -> bool {
    tail.get(..3)
        .is_some_and(|start| start.iter().all(is_base64url))
        && tail
            .iter()
            .find(|byte| !matches!(byte, b'-' | b'_'))
            .is_some_and(u8::is_ascii_alphanumeric)
}

const URL_SECRET_END: [char; 10] = ['?', '#', '"', '\'', ')', ']', '}', '>', ',', ';'];

/// Detects path-embedded credentials inside webhook and bot URLs:
/// - Slack webhooks: `hooks.slack.com/services/T.../B.../<secret>`
/// - Discord webhooks: `discord.com/api/webhooks/<id>/<token>` (or `discordapp.com`)
/// - Telegram bot URLs: `api.telegram.org/bot<id>:<token>`
///
/// Returns the byte span `(start, end)` of the secret portion inside `value`.
pub(crate) fn url_path_secret_span(value: &str) -> Option<(usize, usize)> {
    if !value.contains('/') {
        return None;
    }
    let lower = value.to_ascii_lowercase();
    let after = |marker: &str| {
        let start = lower.find(marker)? + marker.len();
        Some((start, value[start..].split(URL_SECRET_END).next()?))
    };
    let is_id =
        |id: &str, minimum| id.len() >= minimum && id.bytes().all(|byte| byte.is_ascii_digit());
    let is_secret = |secret: &str, minimum| {
        secret.len() >= minimum && secret.as_bytes().iter().all(is_base64url)
    };
    let slack = || {
        let (start, tail) = after("hooks.slack.com/services/")?;
        let mut parts = tail.split('/');
        let mut names = |letter: char| {
            let part = parts.next()?;
            (part.len() >= 2 && part.to_ascii_lowercase().starts_with(letter)).then_some(())
        };
        names('t').and_then(|()| names('b'))?;
        is_secret(parts.next()?, 6).then_some((start, start + tail.len()))
    };
    let discord = |marker| {
        let (start, tail) = after(marker)?;
        let mut parts = tail.split('/');
        let (id, token) = (parts.next()?, parts.next()?);
        (is_id(id, 5) && is_secret(token, 8)).then_some((start, start + id.len() + 1 + token.len()))
    };
    let telegram = || {
        let (start, tail) = after("api.telegram.org/bot")?;
        let bot = tail.split('/').next()?;
        let (id, token) = bot.split_once(':')?;
        (is_id(id, 4) && is_secret(token, 8)).then_some((start, start + bot.len()))
    };
    slack()
        .or_else(|| discord("discord.com/api/webhooks/"))
        .or_else(|| discord("discordapp.com/api/webhooks/"))
        .or_else(telegram)
}

pub(crate) fn sensitive_flag(flag: &str) -> bool {
    is_one_of(
        flag,
        &[
            "-u",
            "--user",
            "--proxy-user",
            "--userpwd",
            "--username",
            "--proxy-username",
        ],
    )
}

pub(crate) fn is_one_of(text: &str, names: &[&str]) -> bool {
    names.iter().any(|name| text.eq_ignore_ascii_case(name))
}

pub(crate) fn sensitive_header(body: &str, mode: Mode) -> bool {
    let body = body
        .strip_prefix("-H")
        .or_else(|| body.strip_prefix("-h"))
        .unwrap_or(body);
    let body = body.trim_start_matches(|character| {
        matches!(character, '\'' | '"' | '\x60') || (mode == Mode::Permission && character == '{')
    });
    body.split_once(':').is_some_and(|(name, _)| {
        let name = if mode == Mode::Permission {
            name.trim_end_matches(['\'', '"', '\x60'])
        } else {
            name
        };
        sensitive_header_name(name, mode)
    })
}

pub(crate) fn sensitive_header_name(name: &str, mode: Mode) -> bool {
    is_one_of(name, &["authorization", "proxy-authorization"])
        || (mode == Mode::Permission && is_one_of(name, &["cookie", "x-api-key", "x-auth-token"]))
}

pub(crate) fn quoted_assignment_syntax(body: &str) -> bool {
    body.len() > 2
        && body.starts_with(['\'', '"'])
        && body.ends_with(['\'', '"'])
        && body[..body.len() - 1].ends_with('=')
}

pub(crate) fn attached_short_value(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() <= 2 || bytes[0] != b'-' || value.contains('=') {
        return false;
    }
    if value.trim_end_matches(['`', '*']).len() == 2 {
        return false;
    }
    match bytes[1] {
        b'P' | b'U' => value.contains(':') || value.contains(['"', '\'']),
        b'p' | b'u' => !is_one_of(
            value,
            &[
                "-password",
                "-pass",
                "-pw",
                "-passwd",
                "-pwd",
                "-path",
                "-print",
                "-print0",
                "-prune",
                "-perm",
                "-port",
                "-profile",
                "-pattern",
                "-prefix",
                "-pretty",
                "-project",
                "-package",
                "-pid",
                "-plain",
                "-uri",
                "-url",
                "-utf8",
                "-update",
                "-uniq",
                "-untracked",
            ],
        ),
        _ => false,
    }
}
