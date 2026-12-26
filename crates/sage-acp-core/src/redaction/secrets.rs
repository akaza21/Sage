use super::credentials::{
    assigned_auth_marker, auth_marker, is_sensitive_prose_flag, is_sensitive_prose_token,
    is_test_count, sensitive_assignment, sensitive_header, sensitive_key,
};
use super::prose::is_non_secret_prose_literal;
use sage_acp_protocol::contract::ContractError;

pub(crate) const REDACTED: &str = "[redacted]";

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PasswordCliContext {
    #[default]
    None,
    ContainerCli,
    ShortLowerP,
    ArchiveLowerAndUpperP,
    Curl,
    Redis,
    Git,
    GitPlainUser,
}

impl PasswordCliContext {
    pub(crate) fn advance(&mut self, token: &str) {
        if matches!(token, ";" | "&&" | "||" | "|" | "&") {
            *self = Self::None;
            return;
        }
        if *self == Self::ContainerCli {
            *self = if token.eq_ignore_ascii_case("login") {
                Self::ShortLowerP
            } else if !token.starts_with('-') {
                Self::None
            } else {
                Self::ContainerCli
            };
            return;
        }
        *self = match (*self, classify_password_cli(token)) {
            (Self::None, Self::None) if is_git(token) => Self::Git,
            (Self::Git | Self::GitPlainUser, Self::None)
                if ["push", "branch", "add", "stash"].contains(&token) =>
            {
                Self::GitPlainUser
            }
            (Self::GitPlainUser, Self::None) if !token.starts_with('-') => Self::Git,
            (current, Self::None) => current,
            (_, found) => found,
        };
    }

    pub(crate) fn is_short_password_flag(self, token: &str) -> bool {
        match self {
            Self::None | Self::ContainerCli | Self::Git | Self::GitPlainUser => false,
            Self::ShortLowerP => token == "-p",
            Self::ArchiveLowerAndUpperP => matches!(token, "-p" | "-P"),
            Self::Curl => curl_login(token) == Some(""),
            Self::Redis => token == "-a",
        }
    }

    pub(crate) fn has_attached_password(self, token: &str) -> bool {
        self == Self::Curl && curl_login(token).is_some_and(|login| login.contains(':'))
    }

    pub(crate) fn is_plain_user_flag(self, token: &str) -> bool {
        self == Self::GitPlainUser && token == "-u"
    }
}

#[derive(Default)]
pub(crate) struct SecretContext {
    next_value: bool,
    pass_label: bool,
    bare_basic_prose: bool,
    authorization_line: bool,
    key_waiting: bool,
    colon_key_waiting: bool,
    password_cli_context: PasswordCliContext,
    quoted_since_cli: bool,
}

impl SecretContext {
    pub(crate) fn next_value(&self) -> bool {
        self.next_value
    }

    pub(crate) fn protects_value(&self) -> bool {
        self.next_value || self.authorization_line
    }

    pub(crate) fn quoted_value_start(&self, body: &str) -> Option<usize> {
        if super::credentials::quoted_assignment_syntax(body) {
            return None;
        }
        if (self.next_value || self.authorization_line) && body.starts_with(['\'', '"']) {
            return Some(0);
        }
        let offset = if body.starts_with("$env:") { 5 } else { 0 };
        let separator = body[offset..].find(['=', ':'])? + offset;
        if !(self.next_value || self.authorization_line || sensitive_key(&body[..separator])) {
            return None;
        }
        body[separator + 1..]
            .starts_with(['\'', '"'])
            .then_some(separator + 1)
    }

    /// Whether no key, flag or header waits for a value.
    pub(crate) fn settled(&self) -> bool {
        !(self.next_value || self.authorization_line || self.key_waiting || self.colon_key_waiting)
    }

    pub(crate) fn finish_value(&mut self) {
        *self = Self {
            password_cli_context: self.password_cli_context,
            quoted_since_cli: self.quoted_since_cli,
            ..Self::default()
        };
    }

    pub(crate) fn redact(
        &mut self,
        body: &str,
        whitespace: &str,
        continued: bool,
        mode: super::Mode,
    ) -> bool {
        if super::credentials::quoted_assignment_syntax(body) {
            return false;
        }
        let separator = self.next_value && !continued && matches!(body, "<" | ":" | "=");
        let was_authorization_line = self.authorization_line;
        let literal_value = continued || self.next_value;
        let non_secret_basic_word = self.bare_basic_prose
            && mode == super::Mode::Prose
            && !self.authorization_line
            && !continued
            && is_ordinary_prose_word(body);
        let pass_count = self.pass_label
            && !continued
            && !self.authorization_line
            && is_test_count(body.trim_end_matches([',', ';', '.', ')']));
        let non_secret_prose_value = non_secret_basic_word
            || pass_count
            || (mode == super::Mode::Prose
                && self.next_value
                && !self.authorization_line
                && !continued
                && is_non_secret_prose_literal(body.trim_end_matches([',', ';', '}', ']'])));
        let structural_flag = self.next_value
            && !continued
            && !body.starts_with(['\'', '"', '`'])
            && is_sensitive_prose_flag(body);
        let header = sensitive_header(body, super::Mode::CommandOutput);
        let redacted = !body.is_empty()
            && !separator
            && !non_secret_prose_value
            && (self.authorization_line
                || literal_value
                || (header
                    && !body.eq_ignore_ascii_case("authorization:")
                    && !body.eq_ignore_ascii_case("proxy-authorization:"))
                || is_sensitive_prose_token(body)
                || self
                    .password_cli_context
                    .has_attached_password(body.trim_matches(['\'', '"', '`'])));
        if !body.is_empty() {
            self.quoted_since_cli = self.password_cli_context != PasswordCliContext::None
                && (self.quoted_since_cli || body.contains(['\'', '"']));
            let token = body.trim_matches(|character: char| {
                matches!(character, '\'' | '"' | '`' | '{' | '}' | ',' | ';')
            });
            if matches!(body, ";" | "&&" | "||" | "|") {
                self.password_cli_context = PasswordCliContext::None;
            } else if !literal_value {
                self.password_cli_context.advance(token);
            }
            self.pass_label = !literal_value && token.eq_ignore_ascii_case("pass:");
            let short_flag = self.password_cli_context.is_short_password_flag(token);
            let closes_code = short_flag && mode == super::Mode::Prose && body.ends_with('`');
            let short_p_password = short_flag && !closes_code;
            if closes_code || (ends_command(body) && !self.quoted_since_cli) {
                self.password_cli_context = PasswordCliContext::None;
            }
            let separated_assignment = token
                .split_once('=')
                .or_else(|| token.split_once(':'))
                .is_some_and(|(key, value)| {
                    sensitive_assignment(key, if token.contains('=') { '=' } else { ':' }, value)
                        && value.trim_matches(['\'', '"', '`']).is_empty()
                });
            self.bare_basic_prose = !literal_value
                && !structural_flag
                && !separator
                && !self.authorization_line
                && mode == super::Mode::Prose
                && body
                    .trim_matches(['"', '\'', '\x60', '(', '[', '{'])
                    .eq("Basic");
            self.next_value = structural_flag
                || separator
                || (!literal_value
                    && (auth_marker(body, mode)
                        || (is_sensitive_prose_flag(body)
                            && !self.password_cli_context.is_plain_user_flag(token))
                        || short_p_password
                        || separated_assignment
                        || (self.key_waiting
                            && (token == "=" || (token == ":" && self.colon_key_waiting)))
                        || assigned_auth_marker(token, mode)));
            self.key_waiting = !literal_value && sensitive_key(token.trim_end_matches(':'));
            self.colon_key_waiting =
                sensitive_assignment(token.trim_end_matches(':'), ':', "value");
            if !literal_value && header {
                self.authorization_line = true;
            }
        }
        if whitespace.contains(['\n', '\r']) {
            self.authorization_line = false;
            self.password_cli_context = PasswordCliContext::None;
            if was_authorization_line || header {
                self.next_value = false;
                self.bare_basic_prose = false;
                self.key_waiting = false;
            }
        }
        redacted
    }
}

pub(crate) struct Bounded {
    pub text: String,
    maximum: usize,
    field: &'static str,
}

impl Bounded {
    pub(crate) fn new(field: &'static str, maximum: usize) -> Self {
        Self {
            text: String::new(),
            maximum,
            field,
        }
    }

    pub(crate) fn push(&mut self, value: &str) -> Result<(), ContractError> {
        if value.len() > self.maximum - self.text.len()
            || self.text.try_reserve(value.len()).is_err()
        {
            return Err(ContractError::InvalidLength {
                field: self.field,
                minimum: 0,
                maximum: self.maximum,
            });
        }
        self.text.push_str(value);
        Ok(())
    }
}

fn classify_password_cli(token: &str) -> PasswordCliContext {
    let base = token
        .rsplit(['/', '\\', '(', '`', '"', '\'', ';', '|', '&'])
        .next()
        .unwrap_or(token);
    let lower = base.to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    match stem {
        "zip" | "unzip" | "7z" | "rar" => PasswordCliContext::ArchiveLowerAndUpperP,
        "docker" | "podman" | "buildah" | "nerdctl" | "helm" => PasswordCliContext::ContainerCli,
        "mysql" | "mariadb" | "mysqldump" | "psql" | "sqlcmd" | "mongo" | "mongosh" | "sshpass"
        | "htpasswd" | "openssl" | "smbclient" | "ftp" | "lftp" | "kinit" | "--user"
        | "--username" => PasswordCliContext::ShortLowerP,
        "curl" => PasswordCliContext::Curl,
        "redis-cli" | "valkey-cli" => PasswordCliContext::Redis,
        _ => PasswordCliContext::None,
    }
}

pub(crate) fn ends_command(word: &str) -> bool {
    word.ends_with(';') && !word.ends_with(r"\;")
}

fn curl_login(token: &str) -> Option<&str> {
    let flags = token.strip_prefix('-')?;
    let login =
        flags.trim_start_matches(|flag| "0123456789#afgijklnpqsvBGIJLMNORSZ".contains(flag));
    login.strip_prefix(['u', 'U'])
}

fn is_git(token: &str) -> bool {
    let word = token.trim_start_matches(['*', '`', '(', '"']);
    matches!(word, "git" | "git.exe")
}

fn is_ordinary_prose_word(body: &str) -> bool {
    let bare = body.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}']);
    !bare.is_empty()
        && bare.len() <= 24
        && bare.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
}
