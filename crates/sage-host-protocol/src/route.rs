use serde::{Deserialize, Deserializer, Serialize, de};

use crate::frame::HelperInTheWay;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RouteError {
    #[error(
        "SSH host must be non-empty, <= 253 bytes, and contain no option prefix or shell characters"
    )]
    InvalidHost,
    #[error(
        "SSH user must be non-empty, <= 128 bytes, and contain no option prefix or shell characters"
    )]
    InvalidUser,
    #[error("SSH port must be between 1 and 65535")]
    InvalidPort,
    #[error("SSH identity file path contains forbidden control or shell characters")]
    InvalidIdentityFile,
    #[error("SSH proxy jump contains forbidden control or shell characters")]
    InvalidProxyJump,
    #[error("Tailscale Serve route must use https:// or wss:// and may not target loopback")]
    InvalidWssUrl,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshTarget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_jump: Option<String>,
}

impl SshTarget {
    pub fn new(
        user: Option<String>,
        host: impl Into<String>,
        port: Option<u16>,
        identity_file: Option<String>,
        proxy_jump: Option<String>,
    ) -> Result<Self, RouteError> {
        let target = Self {
            user,
            host: host.into(),
            port,
            identity_file,
            proxy_jump,
        };
        target.validate()?;
        Ok(target)
    }

    pub fn validate(&self) -> Result<(), RouteError> {
        validate_ssh_token(&self.host, 253, RouteError::InvalidHost)?;
        if let Some(user) = &self.user {
            validate_ssh_token(user, 128, RouteError::InvalidUser)?;
        }
        if self.port == Some(0) {
            return Err(RouteError::InvalidPort);
        }
        if let Some(identity) = &self.identity_file
            && (identity.is_empty()
                || identity.len() > 4096
                || identity.starts_with('-')
                || identity.chars().any(char::is_control)
                || identity
                    .chars()
                    .any(|c| matches!(c, ';' | '&' | '|' | '$' | '`')))
        {
            return Err(RouteError::InvalidIdentityFile);
        }
        if let Some(jump) = &self.proxy_jump {
            validate_ssh_token(jump, 512, RouteError::InvalidProxyJump)?;
        }
        Ok(())
    }

    pub fn is_loopback_host(&self) -> bool {
        is_loopback_name(&self.host)
    }
}

impl<'de> Deserialize<'de> for SshTarget {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct RawSshTarget {
            #[serde(default)]
            user: Option<String>,
            host: String,
            #[serde(default)]
            port: Option<u16>,
            #[serde(default)]
            identity_file: Option<String>,
            #[serde(default)]
            proxy_jump: Option<String>,
        }
        let raw = RawSshTarget::deserialize(deserializer)?;
        Self::new(
            raw.user,
            raw.host,
            raw.port,
            raw.identity_file,
            raw.proxy_jump,
        )
        .map_err(de::Error::custom)
    }
}

fn validate_ssh_token(value: &str, max_len: usize, err: RouteError) -> Result<(), RouteError> {
    if value.is_empty()
        || value.len() > max_len
        || value.starts_with('-')
        || value
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || is_shell_meta(c))
    {
        return Err(err);
    }
    Ok(())
}

fn is_shell_meta(c: char) -> bool {
    matches!(
        c,
        ';' | '&'
            | '|'
            | '$'
            | '`'
            | '('
            | ')'
            | '<'
            | '>'
            | '*'
            | '?'
            | '['
            | ']'
            | '{'
            | '}'
            | '~'
            | '!'
            | '\''
            | '"'
            | '\\'
    )
}

pub fn is_loopback_name(host: &str) -> bool {
    let trimmed = host.trim().trim_start_matches('[').trim_end_matches(']');
    trimmed.eq_ignore_ascii_case("localhost")
        || trimmed == "127.0.0.1"
        || trimmed == "::1"
        || trimmed.starts_with("127.")
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RouteKind {
    TailscaleServeWss { url: String },
    TailscaleSsh { target: SshTarget },
    DirectSsh { target: SshTarget },
}

impl RouteKind {
    pub const fn priority_rank(&self) -> u8 {
        match self {
            Self::TailscaleServeWss { .. } => 3,
            Self::TailscaleSsh { .. } => 2,
            Self::DirectSsh { .. } => 1,
        }
    }

    pub const fn is_wss(&self) -> bool {
        matches!(self, Self::TailscaleServeWss { .. })
    }

    pub const fn is_ssh(&self) -> bool {
        matches!(self, Self::TailscaleSsh { .. } | Self::DirectSsh { .. })
    }

    pub const fn ssh_target(&self) -> Option<&SshTarget> {
        match self {
            Self::TailscaleSsh { target } | Self::DirectSsh { target } => Some(target),
            Self::TailscaleServeWss { .. } => None,
        }
    }

    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::TailscaleServeWss { .. } => "tailscaleServeWss",
            Self::TailscaleSsh { .. } => "tailscaleSsh",
            Self::DirectSsh { .. } => "directSsh",
        }
    }

    pub fn validate(&self) -> Result<(), RouteError> {
        match self {
            Self::TailscaleServeWss { url } => validate_wss_url(url),
            Self::TailscaleSsh { target } | Self::DirectSsh { target } => target.validate(),
        }
    }
}

fn validate_wss_url(url: &str) -> Result<(), RouteError> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed.len() > 2048
        || trimmed.chars().any(char::is_control)
        || trimmed.contains('@')
    {
        return Err(RouteError::InvalidWssUrl);
    }
    let rest = trimmed
        .strip_prefix("wss://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .ok_or(RouteError::InvalidWssUrl)?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = if authority.starts_with('[') {
        authority
            .split(']')
            .next()
            .unwrap_or("")
            .trim_start_matches('[')
    } else {
        authority.split(':').next().unwrap_or("")
    };
    if host.is_empty() || is_loopback_name(host) {
        return Err(RouteError::InvalidWssUrl);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BootstrapStage {
    CheckingBinary,
    DownloadingBinary,
    UploadingBinary,
    StartingDaemon,
    WaitingForSocket,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum HostConnectError {
    #[error("SSH or host authentication failed")]
    AuthFailed,
    #[error("the key file {file} could not be read. Choose another one in Settings > Remote Hosts")]
    KeyFileUnreadable { file: String },
    #[error("host pairing credential expired; re-pair required")]
    AuthExpired,
    #[error("the sign-in was cancelled")]
    SignInCancelled,
    #[error(
        "its SSH key has changed since you last connected. If you expected that, run `ssh-keygen -R \"{known_as}\"` in a terminal, then try again"
    )]
    #[serde(rename_all = "camelCase")]
    HostKeyChanged { known_as: String },
    #[error(
        "another Sage installation answers at this address. If you expected that, remove the host here and add it again"
    )]
    HostIdentityMismatch,
    #[error("refused loopback fallback for remote host")]
    LoopbackRefused,
    #[error("remote sage-host binary SHA-256 verification failed")]
    BinaryVerifyFailed,
    #[error("{0}")]
    HelperInTheWay(HelperInTheWay),
    #[error("transport error: {0}")]
    Transport(String),
}

impl HostConnectError {
    pub const fn is_refused_sign_in(&self) -> bool {
        matches!(self, Self::AuthFailed | Self::KeyFileUnreadable { .. })
    }

    pub const fn needs_a_person(&self) -> bool {
        self.is_refused_sign_in()
            || matches!(
                self,
                Self::HostIdentityMismatch
                    | Self::AuthExpired
                    | Self::SignInCancelled
                    | Self::HostKeyChanged { .. }
            )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum HostConnectionState {
    Disconnected,
    Connecting {
        route: RouteKind,
        attempt: u32,
    },
    Bootstrapping {
        stage: BootstrapStage,
    },
    Authenticating,
    Connected {
        active_route: RouteKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rtt_ms: Option<u32>,
    },
    Reconnecting {
        last_error: HostConnectError,
        next_retry_ms: u64,
    },
    Failed {
        error: HostConnectError,
    },
}

const LONG_PAUSE_MS: u64 = 5_000;

impl HostConnectionState {
    pub const fn is_connecting(&self) -> bool {
        matches!(
            self,
            Self::Connecting { .. }
                | Self::Bootstrapping { .. }
                | Self::Authenticating
                | Self::Reconnecting { .. }
        )
    }

    pub fn active_route(&self) -> Option<&RouteKind> {
        match self {
            Self::Connected { active_route, .. } => Some(active_route),
            _ => None,
        }
    }

    pub fn end_pause(&mut self) -> bool {
        match self {
            Self::Reconnecting { next_retry_ms, .. } => std::mem::take(next_retry_ms) > 0,
            _ => false,
        }
    }

    pub const fn is_in_long_pause(&self) -> bool {
        matches!(self, Self::Reconnecting { next_retry_ms, .. } if *next_retry_ms >= LONG_PAUSE_MS)
    }
}
