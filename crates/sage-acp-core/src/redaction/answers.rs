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
                !has_digit && is_scrambled(piece)
            })
    })
}

fn is_type_name(piece: &str) -> bool {
    ["ed25519", "float32", "float64", "secp256k1"]
        .iter()
        .any(|name| piece.eq_ignore_ascii_case(name))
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
    let vowels = bytes
        .iter()
        .filter(|byte| b"aeiouy".contains(&byte.to_ascii_lowercase()))
        .count();
    bytes.len() >= 10
        && is_mixed
        && (capital_runs > 1
            || vowels * 5 < bytes.len()
            || (bytes.len() >= 16 && capitals * 3 >= bytes.len()))
}
