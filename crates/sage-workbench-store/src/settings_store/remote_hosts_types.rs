use sage_acp_protocol::access_mode::SessionAccessMode;
use serde::{Deserialize, Serialize};

pub const MAX_REMOTE_HOSTS: usize = 32;
pub(super) const DEFAULT_CONNECT_TIMEOUT_SECS: i64 = 15;
pub(super) const MAX_CONNECT_TIMEOUT_SECS: i64 = 300;
pub(super) const MAX_ROUTES_PER_HOST: usize = 16;

macro_rules! wire_str_enum {
    ($vis:vis enum $name:ident $(default $def:ident)? { $($(#[$meta:meta])* $var:ident => $lit:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        $vis enum $name { $($(#[$meta])* $var,)+ }
        impl $name {
            pub const fn as_str(self) -> &'static str { match self { $(Self::$var => $lit,)+ } }
            pub fn parse(raw: &str) -> Option<Self> { match raw { $($lit => Some(Self::$var),)+ _ => None } }
        }
        $(impl Default for $name { fn default() -> Self { Self::$def } })?
    };
}

wire_str_enum! {
    pub enum IdleShutdownPolicy default Exit30m {
        #[serde(rename = "exit30m")] Exit30m => "exit30m",
        #[serde(rename = "keepAlive")] KeepAlive => "keepAlive",
    }
}
wire_str_enum! {
    pub enum TerminalLocalEchoMode default Auto {
        #[serde(rename = "off")] Off => "off",
        #[serde(rename = "auto")] Auto => "auto",
        #[serde(rename = "always")] Always => "always",
    }
}
wire_str_enum! {
    pub enum RemoteHostOsKind {
        #[serde(rename = "linux")] Linux => "linux",
        #[serde(rename = "macOs")] MacOs => "macOs",
        #[serde(rename = "windows")] Windows => "windows",
    }
}
wire_str_enum! {
    pub enum RemoteHostArch {
        #[serde(rename = "x86_64")] X86_64 => "x86_64",
        #[serde(rename = "aarch64")] Aarch64 => "aarch64",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHostSshTarget {
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
    pub proxy_jump: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RemoteHostRoute {
    TailscaleServeWss { url: String },
    TailscaleSsh { target: RemoteHostSshTarget },
    DirectSsh { target: RemoteHostSshTarget },
}

impl RemoteHostRoute {
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::TailscaleServeWss { .. } => "tailscaleServeWss",
            Self::TailscaleSsh { .. } => "tailscaleSsh",
            Self::DirectSsh { .. } => "directSsh",
        }
    }

    pub(super) const fn priority_rank(&self) -> u8 {
        match self {
            Self::TailscaleServeWss { .. } => 3,
            Self::TailscaleSsh { .. } => 2,
            Self::DirectSsh { .. } => 1,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHostSummaryCache {
    pub project_count: u32,
    pub thread_count: u32,
    pub active_turns: u32,
    pub open_requests: u32,
    pub host_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteHostRecord {
    pub host_id: String,
    pub display_name: String,
    pub routes: Vec<RemoteHostRoute>,
    pub preferred_route_kind: Option<String>,
    pub os_kind: Option<RemoteHostOsKind>,
    pub arch: Option<RemoteHostArch>,
    pub tailnet_name: Option<String>,
    pub always_on: bool,
    pub auto_connect: bool,
    pub idle_shutdown_policy: IdleShutdownPolicy,
    pub max_access_mode: SessionAccessMode,
    pub connect_timeout_secs: u16,
    pub last_seen_ms: Option<i64>,
    pub cached_summary: Option<RemoteHostSummaryCache>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteHostsPreferences {
    pub auto_discover_tailscale: bool,
    pub auto_import_ssh_config: bool,
    pub default_idle_policy: IdleShutdownPolicy,
    pub default_connect_timeout_secs: u16,
    pub terminal_local_echo: TerminalLocalEchoMode,
}

/// Whether other computers may use this one, and the port of its tailnet address if it has one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SharingPreferences {
    pub is_shared: bool,
    pub https_port: Option<u16>,
}

impl Default for RemoteHostsPreferences {
    fn default() -> Self {
        Self {
            auto_discover_tailscale: true,
            auto_import_ssh_config: true,
            default_idle_policy: IdleShutdownPolicy::Exit30m,
            default_connect_timeout_secs: DEFAULT_CONNECT_TIMEOUT_SECS as u16,
            terminal_local_echo: TerminalLocalEchoMode::Auto,
        }
    }
}
