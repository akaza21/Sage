use std::borrow::Cow;

use super::Mode;
use super::answers::{Expected, is_login};
pub(crate) use super::tokens::{
    attached_short_value, contains_token, is_one_of, quoted_assignment_syntax, sensitive_header,
    sensitive_header_name,
};

pub(crate) const QUOTES: [char; 3] = ['"', '\'', '`'];
const WRAPPERS: [char; 11] = ['"', '\'', '`', '(', ')', '[', ']', '{', '}', ',', ';'];

const SECRET_PARTS: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "credential",
    "privatekey",
    "apikey",
    "accesskey",
    "secretkey",
    "cookie",
    "sessionid",
];

/// A key is judged both as written and with JSON escapes decoded: an escaped
/// `\u0074oken` names a token, while the `\t` in a path such as
/// `C:\keys\token` is only a separator.
pub fn redact_token(token: &str, redact_next: bool, mode: Mode) -> (&str, bool) {
    let redacted = redact_next
        || is_sensitive_prose_token(token, mode)
        || (sensitive_header(token, Mode::CommandOutput)
            && !token.eq_ignore_ascii_case("authorization:")
            && !token.eq_ignore_ascii_case("proxy-authorization:"));
    let next = !redact_next
        && (auth_marker(token, mode)
            || is_sensitive_prose_flag(token)
            || assigned_auth_marker(token, mode));
    let replacement = if redacted {
        super::secrets::REDACTED
    } else if super::paths::absolute_path(token, mode).is_some() {
        super::paths::system_shell_basename(token).unwrap_or("[path]")
    } else {
        token
    };
    (replacement, next)
}

pub(crate) fn sensitive_key(key: &str) -> bool {
    let key = key.trim_matches(['-', '\'', '"', '\x60', '{', '}', ':', '\\']);
    let key = key.strip_prefix("$env:").unwrap_or(key);
    let decoded = decode_key(key, false);
    sensitive_key_text(&decoded) || (decoded != key && sensitive_key_text(key))
}

fn sensitive_key_text(decoded: &str) -> bool {
    let lower = decoded.to_ascii_lowercase();
    let normalized: String = lower
        .chars()
        .filter(|character| !matches!(character, '-' | '_' | '.' | '[' | ']'))
        .collect();
    let normalized = normalized.trim_end_matches(|character: char| character.is_ascii_digit());
    if matches!(normalized, "sessionupdate" | "passthru") {
        return false;
    }
    if matches!(
        normalized,
        "secrets"
            | "passwords"
            | "credentials"
            | "awsaccesskeyid"
            | "authorization"
            | "proxyauthorization"
            | "sig"
            | "xamzsignature"
            | "xgoogsignature"
    ) || SECRET_PARTS.iter().any(|part| normalized.contains(part))
        || normalized
            .match_indices("secret")
            .any(|(index, _)| !normalized[index + 6..].starts_with("ary"))
        || sensitive_token_key(&lower)
        || sensitive_token_key(normalized)
    {
        return true;
    }
    let bytes = decoded.as_bytes();
    let mut start = 0;
    for index in 0..=bytes.len() {
        let separator = bytes
            .get(index)
            .is_some_and(|byte| matches!(byte, b'_' | b'-' | b'.' | b'\\' | b'"' | b'[' | b']'));
        let camel = index > start
            && bytes.get(index).is_some_and(u8::is_ascii_uppercase)
            && (bytes[index - 1].is_ascii_lowercase()
                || bytes.get(index + 1).is_some_and(u8::is_ascii_lowercase));
        if index == bytes.len() || separator || camel {
            if [
                "p",
                "pass",
                "pw",
                "key",
                "pwd",
                "auth",
                "authorization",
                "session",
            ]
            .iter()
            .chain(SECRET_PARTS.iter())
            .any(|part| decoded[start..index].eq_ignore_ascii_case(part))
            {
                return true;
            }
            start = index + usize::from(separator);
        }
    }
    false
}

pub(crate) fn public_token_key(key: &str) -> bool {
    matches!(
        decode_key(key, false).to_ascii_lowercase().as_str(),
        "token_count"
            | "token-count"
            | "token_counts"
            | "token_count_total"
            | "tokenization"
            | "detokenize"
    )
}

fn sensitive_token_key(key: &str) -> bool {
    key.match_indices("token").any(|(index, _)| {
        let suffix = &key[index + 5..];
        !suffix.starts_with('s')
            && !suffix.starts_with("iz")
            && !matches!(
                suffix,
                "count"
                    | "_count"
                    | "-count"
                    | "counts"
                    | "_counts"
                    | "counttotal"
                    | "_count_total"
            )
    })
}

pub(crate) fn is_test_count(value: &str) -> bool {
    (1..=3).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit())
}

pub(crate) fn sensitive_assignment(key: &str, separator: char, value: &str) -> bool {
    let bare = key.trim_matches(['-', '\'', '"', '\x60', '{', '}', '\\']);
    if separator == ':' {
        if super::locations::file_reference(bare, value) {
            return false;
        }
        if is_one_of(bare, &["passwords", "credentials", "sig"]) {
            return false;
        }
        if is_one_of(bare, &["key", "session"])
            && (value.is_empty()
                || (bare.eq_ignore_ascii_case("session") && value.parse::<f64>().is_ok()))
        {
            return false;
        }
    }
    if bare == "p" && value.parse::<f64>().is_ok() {
        return false;
    }
    if is_non_secret_prose_session_id(bare, value) {
        return false;
    }
    sensitive_key(key)
}

/// Short example ACP/JSON-RPC `sessionId` placeholders such as `"sess_1"` in
/// assistant prose examples (distinct from opaque credentials or lowercase
/// cookie keys like `sessionid`).
pub(crate) fn is_non_secret_prose_session_id(key: &str, value: &str) -> bool {
    let bare = key.trim_matches(['-', '\'', '"', '\x60', '{', '}', ',', ';', '\\']);
    if bare != "sessionId" {
        return false;
    }
    let trimmed = value.trim();
    let quoted = ['"', '\'']
        .into_iter()
        .find_map(|quote| trimmed.strip_prefix(quote)?.split_once(quote));
    let Some((inner, after)) = quoted else {
        return false;
    };
    if !after.is_empty()
        && !after.starts_with([',', ';', '}', ']', ')'])
        && !after.starts_with(char::is_whitespace)
    {
        return false;
    }
    inner.len() <= 24
        && ["sess_", "sess-", "session_", "session-"]
            .iter()
            .any(|prefix| inner.starts_with(prefix))
        && inner.as_bytes().iter().all(super::tokens::is_base64url)
        && !contains_token(inner)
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

pub(crate) fn is_sensitive_prose_flag(input: &str) -> bool {
    let flag = input.trim_matches(['"', '\'', '\x60', ',', ';']);
    flag.starts_with('-')
        && flag != "-p"
        && flag != "-P"
        && !attached_short_value(flag)
        && !flag.contains(['=', ':'])
        && (sensitive_flag(flag) || sensitive_key(flag))
}

pub(crate) fn is_sensitive_prose_token(input: &str, mode: Mode) -> bool {
    let is_answer = mode == Mode::Answer;
    let token = input.trim_matches(WRAPPERS);
    let assigned = token.split(['?', '&']).any(|part| {
        assigned_parts(part).any(|(key, separator, value)| {
            !value.is_empty()
                && if is_answer {
                    let value = &value[..super::scalars::value_end(value, 0)];
                    (sensitive_assignment(key, separator, value)
                        || (separator == '=' && sensitive_flag(key)))
                        && Expected::after(key).hides(value)
                } else {
                    sensitive_assignment(key, separator, value)
                }
        })
    });
    assigned
        || (inline_auth(token)
            && (!is_answer
                || token
                    .split_once(':')
                    .is_some_and(|(_, value)| Expected::Secret.hides(value))))
        || (attached_short_value(token)
            && (!is_answer || !matches!(token.as_bytes()[1], b'u' | b'U') || is_login(&token[2..])))
        || has_userinfo(token)
        || contains_token(token)
}

/// Every `key=value` or `key:value` reading of a token. A key starts after the
/// previous separator, `/`, or JSON pair boundary (`,`, `;`, `{`), so
/// `C:\keys\token=…`, `/srv/x\token=…`, and `{"a":1,"sessionId":"sess_1"}`
/// are each judged by their own key name.
fn assigned_parts(part: &str) -> impl Iterator<Item = (&str, char, &str)> {
    let mut key_start = 0;
    part.char_indices().filter_map(move |(index, character)| {
        if !matches!(character, '=' | ':' | '/' | ',' | ';' | '{') {
            return None;
        }
        let key = &part[key_start..index];
        key_start = index + 1;
        matches!(character, '=' | ':').then(|| (key, character, &part[index + 1..]))
    })
}

/// The byte span of a URL's userinfo, as in `https://u:pw@host/`.
pub(crate) fn url_userinfo(token: &str) -> Option<(usize, usize)> {
    let start = ["://", r":\/\/"]
        .iter()
        .find_map(|delimiter| token.find(delimiter).map(|index| index + delimiter.len()))?;
    let authority = token[start..].split(['/', '?', '#']).next()?;
    Some((start, start + authority.rfind('@')?))
}

/// Whether a token carries `user:password@` credentials anywhere: in a URL's
/// userinfo or in any segment of a path such as `/srv/u:pw@db/x`.
pub(crate) fn has_userinfo(token: &str) -> bool {
    url_userinfo(token).is_some() || super::tokens::segment_userinfo(token).is_some()
}

pub(crate) fn decode_key(key: &str, escaped: bool) -> String {
    let key = if escaped {
        Cow::Owned(key.replace("\\\\", "\\"))
    } else {
        Cow::Borrowed(key)
    };
    let mut output = String::with_capacity(key.len());
    let mut rest = &*key;
    while let Some(at) = rest.find('\\') {
        output.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let (character, length) = json_escape(rest).unwrap_or(('\\', 0));
        output.push(character);
        rest = &rest[length..];
    }
    output.push_str(rest);
    output
}

fn json_escape(escape: &str) -> Option<(char, usize)> {
    let character = match escape.chars().next()? {
        same @ ('"' | '\\' | '/') => same,
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        'b' => '\u{8}',
        'f' => '\u{c}',
        'u' => {
            let digits = escape.get(1..5)?;
            let is_hex = digits.bytes().all(|digit| digit.is_ascii_hexdigit());
            let code = u32::from_str_radix(digits, 16).ok().filter(|_| is_hex)?;
            return Some((char::from_u32(code)?, 5));
        }
        _ => return None,
    };
    Some((character, 1))
}

pub(crate) fn encode_text(text: &str, escaped: bool) -> String {
    let encoded = text.replace('\\', "\\\\").replace('"', "\\\"");
    if escaped {
        encoded.replace('\\', "\\\\")
    } else {
        encoded
    }
}

pub(crate) fn auth_scheme(value: &str) -> bool {
    scheme_name(value).is_some()
}

fn scheme_name(value: &str) -> Option<&'static str> {
    ["bearer", "basic", "token", "digest", "negotiate"]
        .into_iter()
        .find(|name| value.eq_ignore_ascii_case(name))
}

pub(crate) fn auth_marker(value: &str, mode: Mode) -> bool {
    if mode == Mode::Permission {
        let scheme = scheme_name(value.trim_end_matches(':'));
        return matches!(scheme, Some("bearer" | "basic"));
    }
    let scheme = scheme_name(value.trim_matches(WRAPPERS).trim_end_matches(':'));
    if mode == Mode::CommandOutput || scheme == Some("bearer") {
        return scheme.is_some();
    }
    let trimmed = value
        .trim_start_matches(['"', '\'', '`', '(', '[', '{', ',', ';'])
        .trim_end_matches(QUOTES);
    let bare = trimmed.trim_end_matches(':');
    match scheme_name(bare) {
        Some("basic") if bare.starts_with('B') => true,
        scheme => scheme.is_some() && trimmed.ends_with(':'),
    }
}

pub(crate) fn auth_continuation(value: &str, mode: Mode) -> bool {
    match scheme_name(value) {
        Some("digest" | "negotiate") => mode != Mode::Permission,
        scheme => scheme.is_some(),
    }
}

pub(crate) fn assigned_auth_marker(value: &str, mode: Mode) -> bool {
    let assignment = if mode == Mode::Permission {
        value.rsplit_once('=')
    } else {
        value.split_once('=')
    };
    assignment.is_some_and(|(_, scheme)| {
        if mode == Mode::Permission {
            scheme_name(scheme) == Some("bearer")
        } else {
            auth_marker(scheme, mode)
        }
    })
}

pub(crate) fn inline_auth(value: &str) -> bool {
    value.split_once(':').is_some_and(|(kind, credential)| {
        auth_marker(kind, Mode::Permission) && !credential.is_empty()
    })
}
