use std::{fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, de};
use uuid::Uuid;

pub const MAX_REMOTE_PATH_BYTES: usize = 32_768;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HostIdError {
    #[error("host instance id must be a valid UUID")]
    InvalidHostInstanceId,
    #[error(
        "remote path must be non-empty, contain no NUL bytes, and fit within {MAX_REMOTE_PATH_BYTES} bytes"
    )]
    InvalidRemotePath,
}

/// Immutable 128-bit identity generated once per remote `sage-host` profile directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HostInstanceId(Uuid);

impl HostInstanceId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    pub const fn from_uuid(uuid: Uuid) -> Self {
        Self(uuid)
    }

    pub const fn as_uuid(&self) -> Uuid {
        self.0
    }

    pub fn parse(raw: &str) -> Result<Self, HostIdError> {
        let trimmed = raw.trim();
        let uuid = Uuid::parse_str(trimmed).map_err(|_| HostIdError::InvalidHostInstanceId)?;
        Ok(Self(uuid))
    }

    pub fn short_fingerprint(&self) -> String {
        let simple = self.0.simple().to_string();
        simple[..8].to_owned()
    }
}

impl Default for HostInstanceId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for HostInstanceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.hyphenated())
    }
}

impl FromStr for HostInstanceId {
    type Err = HostIdError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

/// Identifies either the in-process local workbench host or a remote `sage-host` instance.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "instanceId", rename_all = "camelCase")]
pub enum HostId {
    #[default]
    Local,
    Remote(HostInstanceId),
}

impl HostId {
    pub const fn is_local(self) -> bool {
        matches!(self, Self::Local)
    }

    pub const fn is_remote(self) -> bool {
        matches!(self, Self::Remote(_))
    }

    pub const fn instance_id(self) -> Option<HostInstanceId> {
        match self {
            Self::Local => None,
            Self::Remote(id) => Some(id),
        }
    }
}

impl fmt::Display for HostId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Local => f.write_str("local"),
            Self::Remote(id) => write!(f, "remote:{id}"),
        }
    }
}

/// Typed key wrapper scoping project, chat, or resource identifiers to a specific `HostId`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostScoped<T> {
    pub host_id: HostId,
    pub value: T,
}

impl<T> HostScoped<T> {
    pub const fn new(host_id: HostId, value: T) -> Self {
        Self { host_id, value }
    }

    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> HostScoped<U> {
        HostScoped {
            host_id: self.host_id,
            value: f(self.value),
        }
    }
}

/// Opaque UTF-8 display path from a remote OS. Never converted to `std::path::PathBuf` on the client.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct RemotePath(String);

impl RemotePath {
    pub fn new(raw: impl Into<String>) -> Result<Self, HostIdError> {
        let value = raw.into();
        if value.is_empty() || value.len() > MAX_REMOTE_PATH_BYTES || value.contains('\0') {
            return Err(HostIdError::InvalidRemotePath);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn basename(&self, os: RemoteOsKind) -> &str {
        let sep = os.path_separator();
        let trimmed = self.0.trim_end_matches(sep);
        if trimmed.is_empty() {
            return &self.0;
        }
        trimmed
            .rsplit(sep)
            .next()
            .filter(|part| !part.is_empty())
            .unwrap_or(trimmed)
    }

    pub fn join_display(&self, os: RemoteOsKind, relative: &str) -> Result<Self, HostIdError> {
        let sep = os.path_separator();
        let base = self.0.trim_end_matches(['/', '\\']);
        let rel = relative.trim_start_matches(['/', '\\']);
        let joined = if rel.is_empty() {
            base.to_owned()
        } else if base.is_empty() {
            format!("{sep}{rel}")
        } else {
            let normalized = if os == RemoteOsKind::Windows {
                rel.replace('/', "\\")
            } else {
                rel.replace('\\', "/")
            };
            format!("{base}{sep}{normalized}")
        };
        Self::new(joined)
    }
}

impl<'de> Deserialize<'de> for RemotePath {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::new(raw).map_err(de::Error::custom)
    }
}

impl fmt::Display for RemotePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteOsKind {
    Linux,
    MacOs,
    Windows,
}

impl RemoteOsKind {
    pub const fn path_separator(self) -> char {
        match self {
            Self::Linux | Self::MacOs => '/',
            Self::Windows => '\\',
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::MacOs => "macOs",
            Self::Windows => "windows",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RemoteArch {
    #[serde(rename = "x86_64")]
    X86_64,
    #[serde(rename = "aarch64")]
    Aarch64,
}

impl RemoteArch {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Aarch64 => "aarch64",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteServerKind {
    StdioProxy,
    Daemon,
    TailscaleServe,
}
