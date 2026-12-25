use crate::host_tools::{AgentsCapability, ArtifactCapability};
use sage_core::text::clip_utf8;
use serde_json::{Map, Value, json};
use std::fmt;
use std::sync::Arc;

pub(crate) mod channel;
mod claude;
mod codex_tuning;
pub(crate) mod envelope;
pub(crate) mod http;
pub(crate) mod inventory;

pub use channel::{McpChangedV1, McpChannel, McpNoticeSink};
pub use envelope::JsonRpcEnvelope;
pub use http::McpHeader;

const BROWSER_MCP_SERVER_NAME: &str = "sage-browser";
const MAX_SERVERS: usize = 32;
const MAX_NAME: usize = 128;
const MAX_COMMAND: usize = 16_384;
const MAX_ARGS: usize = 64;
const MAX_ARG: usize = 4_096;
const MAX_ENV: usize = 32;
const MAX_ENV_NAME: usize = 128;
const MAX_ENV_VALUE: usize = 4_096;

#[derive(Clone, PartialEq, Eq)]
pub struct McpEnv {
    name: String,
    value: String,
}

impl McpEnv {
    pub fn new(name: String, value: String) -> Self {
        Self { name, value }
    }
}

impl fmt::Debug for McpEnv {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpEnv")
            .field("name", &self.name)
            .field("value", &"[redacted]")
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum McpServerDescriptor {
    Stdio {
        name: String,
        command: String,
        args: Vec<String>,
        env: Vec<McpEnv>,
    },
    Http {
        name: String,
        url: String,
        headers: Vec<McpHeader>,
    },
    Sse {
        name: String,
        url: String,
        headers: Vec<McpHeader>,
    },
}

impl fmt::Debug for McpServerDescriptor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpServerDescriptor")
            .field("transport", &self.transport())
            .field("name", &self.name())
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpDescriptorError {
    Invalid,
    Capacity,
}

impl McpEnv {
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(name: &str, value: &str) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
        }
    }
}

impl McpServerDescriptor {
    #[cfg(any(test, feature = "test-support"))]
    pub fn stdio_for_test(name: &str, command: &str, args: &[&str], env: Vec<McpEnv>) -> Self {
        Self::Stdio {
            name: name.into(),
            command: command.into(),
            args: args.iter().map(|arg| (*arg).into()).collect(),
            env,
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Stdio { name, .. } | Self::Http { name, .. } | Self::Sse { name, .. } => name,
        }
    }

    fn transport(&self) -> &'static str {
        match self {
            Self::Stdio { .. } => "stdio",
            Self::Http { .. } => "http",
            Self::Sse { .. } => "sse",
        }
    }

    fn env(&self) -> &[McpEnv] {
        match self {
            Self::Stdio { env, .. } => env,
            Self::Http { .. } | Self::Sse { .. } => &[],
        }
    }

    fn has_headers(&self) -> bool {
        matches!(self, Self::Http { headers, .. } | Self::Sse { headers, .. } if !headers.is_empty())
    }

    fn validate(&self) -> Result<(), McpDescriptorError> {
        if !valid_text(self.name(), MAX_NAME) {
            return Err(McpDescriptorError::Invalid);
        }
        match self {
            Self::Stdio {
                command, args, env, ..
            } => {
                if !valid_text(command, MAX_COMMAND) || !absolute_path(command) {
                    return Err(McpDescriptorError::Invalid);
                }
                if args.len() > MAX_ARGS || env.len() > MAX_ENV {
                    return Err(McpDescriptorError::Capacity);
                }
                if args.iter().any(|arg| !valid_text(arg, MAX_ARG))
                    || env.iter().any(|item| {
                        !valid_env_name(&item.name) || !valid_text(&item.value, MAX_ENV_VALUE)
                    })
                {
                    return Err(McpDescriptorError::Invalid);
                }
                Ok(())
            }
            Self::Http { url, headers, .. } | Self::Sse { url, headers, .. } => {
                http::validate_http_descriptor(url, headers)
            }
        }
    }

    fn wire(&self) -> Value {
        let pair = |name: &str, value: &str| json!({"name": name, "value": value});
        match self {
            Self::Stdio {
                name,
                command,
                args,
                env,
            } => json!({
                "name": name,
                "command": command,
                "args": args,
                "env": env.iter().map(|item| pair(&item.name, &item.value)).collect::<Vec<_>>(),
            }),
            Self::Http { name, url, headers } | Self::Sse { name, url, headers } => json!({
                "type": self.transport(),
                "name": name,
                "url": url,
                "headers": headers.iter().map(|item| pair(item.name(), item.value())).collect::<Vec<_>>(),
            }),
        }
    }
}

fn valid_text(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

fn valid_env_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_ENV_NAME
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        && !value.as_bytes()[0].is_ascii_digit()
}

fn absolute_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    value.starts_with('/')
        || value.starts_with("\\\\")
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/'))
}

#[derive(Clone, Default)]
pub struct McpAdmission {
    servers: Vec<McpServerDescriptor>,
    /// Whether the server named `sage-browser` is Sage's own. No other server may have that name.
    has_browser: bool,
    browser_unavailable_notice: Option<&'static str>,
    artifact_capability: Option<Arc<dyn ArtifactCapability>>,
    agents_capability: Option<Arc<dyn AgentsCapability>>,
}

impl fmt::Debug for McpAdmission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpAdmission")
            .field("server_count", &self.servers.len())
            .finish()
    }
}

impl McpAdmission {
    pub fn set_artifact_capability(&mut self, capability: Arc<dyn ArtifactCapability>) {
        self.artifact_capability = Some(capability);
    }

    pub fn artifact_capability(&self) -> Option<&Arc<dyn ArtifactCapability>> {
        self.artifact_capability.as_ref()
    }

    pub fn set_agents_capability(&mut self, capability: Arc<dyn AgentsCapability>) {
        self.agents_capability = Some(capability);
    }

    pub fn agents_capability(&self) -> Option<&Arc<dyn AgentsCapability>> {
        self.agents_capability.as_ref()
    }

    pub fn push_server(
        &mut self,
        descriptor: McpServerDescriptor,
    ) -> Result<(), McpDescriptorError> {
        descriptor.validate()?;
        if self.servers.len() >= MAX_SERVERS
            || self
                .servers
                .iter()
                .any(|existing| existing.name() == descriptor.name())
        {
            return Err(McpDescriptorError::Invalid);
        }
        self.servers.push(descriptor);
        Ok(())
    }

    pub fn browser_failure_detail(&self, error: &str) -> String {
        let mut browser = self.servers.iter().filter(|_| self.has_browser);
        let Some(token) = browser
            .find(|server| server.name() == BROWSER_MCP_SERVER_NAME)
            .and_then(|browser| {
                let mut env = browser.env().iter();
                env.find(|item| item.name == "SAGE_BROWSER_MCP_TOKEN")
            })
            .map(|item| item.value.as_str())
        else {
            return "browser descriptor unavailable; raw detail withheld".to_owned();
        };
        if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return "browser startup detail withheld; invalid token descriptor".to_owned();
        }
        let redacted = error.replace(token, "[redacted]");
        if token.as_bytes().windows(8).any(|fragment| {
            redacted
                .as_bytes()
                .windows(8)
                .any(|candidate| candidate == fragment)
        }) {
            return "browser startup detail withheld; possible token fragment".to_owned();
        }
        let sanitized = crate::redaction::sanitize_diagnostic_text(&redacted);
        if sanitized.len() <= 512 {
            return sanitized;
        }
        format!("{}…", clip_utf8(&sanitized, 509))
    }

    /// Every server by name, each written the way one harness reads it.
    fn config_servers(
        &self,
        write: impl Fn(&McpServerDescriptor) -> Value,
    ) -> Result<Map<String, Value>, McpDescriptorError> {
        let mut servers = Map::new();
        for server in &self.servers {
            let name = server.name();
            if name == BROWSER_MCP_SERVER_NAME && !self.has_browser {
                return Err(McpDescriptorError::Invalid);
            }
            servers.insert(name.to_owned(), write(server));
        }
        Ok(servers)
    }

    pub fn codex_config(&self) -> Result<Option<Value>, McpDescriptorError> {
        if self.servers.is_empty() {
            return Ok(None);
        }
        let env_names = |server: &McpServerDescriptor| -> Vec<String> {
            server.env().iter().map(|item| item.name.clone()).collect()
        };
        let servers = self.config_servers(|server| match server {
            McpServerDescriptor::Stdio {
                name,
                command,
                args,
                ..
            } => {
                let mut config = json!({
                    "command": command,
                    "args": args,
                    "env_vars": env_names(server),
                    "required": false
                });
                codex_tuning::apply_codex_server_tuning(name, &mut config);
                config
            }
            McpServerDescriptor::Http { url, .. } | McpServerDescriptor::Sse { url, .. } => {
                json!({"url": url, "required": false})
            }
        })?;
        let shell_exclusions: Vec<_> = self.servers.iter().flat_map(env_names).collect();
        Ok(Some(json!({
            "mcp_servers": servers,
            "shell_environment_policy": {"exclude": shell_exclusions}
        })))
    }

    pub fn browser_stdio(
        command: String,
        environment: [(String, String); 4],
    ) -> Result<Self, McpDescriptorError> {
        let mut admission = Self {
            has_browser: true,
            ..Self::default()
        };
        admission.push_server(McpServerDescriptor::Stdio {
            name: BROWSER_MCP_SERVER_NAME.into(),
            command,
            args: vec![crate::host_tools::HELPER_ARGUMENT.into()],
            env: environment
                .into_iter()
                .map(|(name, value)| McpEnv { name, value })
                .collect(),
        })?;
        Ok(admission)
    }

    /// Retain a bounded notice while discarding every browser descriptor and
    /// environment entry before runtime construction.
    #[cfg(windows)]
    pub fn without_browser_tools(notice: &'static str) -> Self {
        Self {
            browser_unavailable_notice: Some(notice),
            ..Self::default()
        }
    }

    pub fn take_browser_unavailable_notice(&mut self) -> Option<&'static str> {
        self.browser_unavailable_notice.take()
    }

    pub fn has_http_or_sse(&self) -> bool {
        self.servers
            .iter()
            .any(|server| !matches!(server, McpServerDescriptor::Stdio { .. }))
    }

    pub fn wire(&self) -> Vec<Value> {
        self.servers.iter().map(McpServerDescriptor::wire).collect()
    }
}
