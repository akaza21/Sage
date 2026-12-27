//! What an answer hides after a key, a flag or an auth scheme: only a value
//! that itself looks like a secret, so code and sentences stay as written.

use super::{
    credentials::{QUOTES, sensitive_flag},
    tokens::contains_token,
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Expected {
    #[default]
    Secret,
    Password,
    Login,
    Any,
}

impl Expected {
    pub(crate) fn after(name: &str) -> Self {
        let name = name.trim_matches(|character: char| {
            !character.is_ascii_alphabetic() && character != '-' && character != '_'
        });
        let lower = name.trim_end_matches(['-', '_']).to_ascii_lowercase();
        if sensitive_flag(name) {
            Self::Login
        } else if ["password", "passwd", "passphrase", "pass", "pwd", "pw"]
            .iter()
            .any(|word| lower.ends_with(word))
        {
            Self::Password
        } else {
            Self::Secret
        }
    }

    pub(crate) fn hides(self, value: &str) -> bool {
        match self {
            Self::Any => true,
            Self::Login => is_login(value),
            Self::Secret | Self::Password => looks_secret(value, self == Self::Password),
        }
    }
}

pub(crate) fn is_login(value: &str) -> bool {
    let value = value
        .trim_start_matches(['\\', '"', '\'', '`'])
        .trim_end_matches(['\\', '"', '\'', '`', ',', ';', '.', ')']);
    let Some((name, password)) = value.split_once(':') else {
        return false;
    };
    let is_number = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    let is_variable = password.strip_prefix('$').is_some_and(|rest| {
        rest.starts_with(['(', '{'])
            || rest
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte == b'_')
    });
    !name.is_empty()
        && !password.is_empty()
        && !(is_number(name) && is_number(password))
        && !is_variable
        && !password.starts_with("//")
        && !(password.starts_with('<') && password.ends_with('>'))
        && !(name.len() == 1 && password.starts_with('\\'))
}

fn looks_secret(value: &str, is_password: bool) -> bool {
    const LEAST: usize = 7;
    const LEAST_IN_PATH: usize = 16;
    const LEAST_SPLIT: usize = 12;
    let bare = value.trim_start_matches(['\\', '"', '\'', '`']);
    let is_quoted = value.trim_start_matches('\\').starts_with(QUOTES);
    let is_container = bare.starts_with(['{', '[']);
    if contains_token(value) {
        return true;
    }
    if !is_quoted
        && !is_container
        && (bare.trim_start_matches('(').contains(['(', '[']) || bare.starts_with(['$', '<', '&']))
    {
        return false;
    }
    let symbols = symbols_inside(bare);
    if (is_password && symbols > 0) || (is_quoted && symbols > 1) {
        return true;
    }
    let is_path = ["~/", "./", "../", "/"]
        .iter()
        .any(|start| bare.starts_with(start));
    let least = if is_container || (is_path && !is_password) {
        LEAST_IN_PATH
    } else {
        LEAST
    };
    let is_one_word = !is_container && bare.split_whitespace().nth(1).is_none();
    if is_password && is_one_word && bare.bytes().any(|byte| byte.is_ascii_digit()) {
        return true;
    }
    bare.split_whitespace().any(|word| {
        let mut split = 0;
        word.split(|character: char| !character.is_ascii_alphanumeric())
            .any(|piece| {
                let has_digit = piece.bytes().any(|byte| byte.is_ascii_digit());
                let has_letter = piece.bytes().any(|byte| byte.is_ascii_alphabetic());
                if has_digit && has_letter && !is_type_name(piece) {
                    split += piece.len();
                    return piece.len() >= least || (least == LEAST && split >= LEAST_SPLIT);
                }
                is_unbroken_secret(piece) || (!has_digit && is_scrambled(piece))
            })
    })
}

fn is_type_name(piece: &str) -> bool {
    ["ed25519", "float32", "float64", "secp256k1"]
        .iter()
        .any(|name| piece.eq_ignore_ascii_case(name))
}

/// Symbols that code and names do not put directly between two letters or digits.
fn symbols_inside(value: &str) -> usize {
    value
        .as_bytes()
        .windows(3)
        .filter(|around| {
            b"!#$%*@^".contains(&around[1])
                && around[0].is_ascii_alphanumeric()
                && around[2].is_ascii_alphanumeric()
        })
        .count()
}

fn vowels(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .filter(|byte| b"aeiouy".contains(&byte.to_ascii_lowercase()))
        .count()
}

/// A long run of hex, of digits, or of letters in one case that no words are made of.
fn is_unbroken_secret(piece: &str) -> bool {
    let bytes = piece.as_bytes();
    let is_one_case =
        bytes.iter().all(u8::is_ascii_lowercase) || bytes.iter().all(u8::is_ascii_uppercase);
    bytes.len() >= 16
        && (bytes.iter().all(u8::is_ascii_hexdigit)
            || (is_one_case && vowels(bytes) * 4 < bytes.len()))
}

/// Mixed-case letters no name is made of, such as `dXNlcjpwYXNz`.
fn is_scrambled(piece: &str) -> bool {
    let bytes = piece.as_bytes();
    let is_mixed =
        bytes.iter().any(u8::is_ascii_lowercase) && bytes.iter().any(u8::is_ascii_uppercase);
    let capital_runs = bytes
        .split(|byte| !byte.is_ascii_uppercase())
        .filter(|run| run.len() > 1)
        .count();
    let capitals = bytes
        .iter()
        .filter(|byte| byte.is_ascii_uppercase())
        .count();
    let humps = bytes
        .windows(2)
        .filter(|pair| pair[0].is_ascii_lowercase() && pair[1].is_ascii_uppercase())
        .count();
    bytes.len() >= 10
        && is_mixed
        && (capital_runs > 1
            || humps * 3 > bytes.len()
            || vowels(bytes) * 5 < bytes.len()
            || (bytes.len() >= 16 && capitals * 3 >= bytes.len()))
}
