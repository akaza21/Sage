use crate::host_tools::ArtifactCapability;
use serde_json::{Value, json};
use std::fmt;
use std::sync::Arc;

mod browser_notice;
pub(crate) mod channel;
mod claude;
pub(crate) mod envelope;
pub(crate) mod http;
pub(crate) mod inventory;

pub use channel::{McpChangedV1, McpChannel, McpNoticeSink};
pub use envelope::JsonRpcEnvelope;
pub use http::McpHeader;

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
    BrowserStdio(BrowserStdio),
}

#[derive(Clone, PartialEq, Eq)]
pub struct BrowserStdio {
    command: String,
    args: Vec<String>,
    env: Vec<McpEnv>,
}

impl fmt::Debug for McpServerDescriptor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (transport, name) = match self {
            Self::Stdio { name, .. } => ("stdio", name.as_str()),
            Self::Http { name, .. } => ("http", name.as_str()),
            Self::Sse { name, .. } => ("sse", name.as_str()),
            Self::BrowserStdio(..) => ("stdio", "sage-browser"),
        };
        f.debug_struct("McpServerDescriptor")
            .field("transport", &transport)
            .field("name", &name)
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
            Self::BrowserStdio(..) => "sage-browser",
        }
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
            }
            Self::Http { url, headers, .. } | Self::Sse { url, headers, .. } => {
                http::validate_http_descriptor(url, headers)?;
            }
            Self::BrowserStdio(browser) => {
                McpServerDescriptor::Stdio {
                    name: "sage-browser".into(),
                    command: browser.command.clone(),
                    args: browser.args.clone(),
                    env: browser.env.clone(),
                }
                .validate()?;
            }
        }
        Ok(())
    }

    fn wire(&self) -> Value {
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
                "env": env.iter().map(|item| json!({"name":item.name,"value":item.value})).collect::<Vec<_>>(),
            }),
            Self::Http { name, url, headers } => http::wire_http_server("http", name, url, headers),
            Self::Sse { name, url, headers } => http::wire_http_server("sse", name, url, headers),
            Self::BrowserStdio(browser) => json!({
                "name": "sage-browser",
                "command": browser.command,
                "args": browser.args,
                "env": browser.env.iter().map(|item| json!({"name":item.name,"value":item.value})).collect::<Vec<_>>(),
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

#[derive(Clone)]
pub struct McpAdmission {
    servers: Vec<McpServerDescriptor>,
    browser_unavailable_notice: Option<&'static str>,
    artifact_capability: Option<Arc<dyn ArtifactCapability>>,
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
    #[cfg(all(windows, feature = "fixture", debug_assertions))]
    pub fn is_empty(&self) -> bool {
        self.servers.is_empty()
    }

    pub fn browser_failure_detail(&self, error: &str) -> String {
        let Some(token) = self.servers.iter().find_map(|server| match server {
            McpServerDescriptor::BrowserStdio(browser) => browser
                .env
                .iter()
                .find(|item| item.name == "SAGE_BROWSER_MCP_TOKEN")
                .map(|item| item.value.as_str()),
            _ => None,
        }) else {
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
        let mut end = 509;
        while !sanitized.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}…", &sanitized[..end])
    }

    pub fn codex_config(&self) -> Result<Option<Value>, McpDescriptorError> {
        if self.servers.is_empty() {
            return Ok(None);
        }
        let mut servers = serde_json::Map::new();
        let mut shell_exclusions = Vec::new();
        for server in &self.servers {
            let (name, command, args, env, browser) = match server {
                McpServerDescriptor::Stdio {
                    name,
                    command,
                    args,
                    env,
                } => (name.as_str(), command, args, env, false),
                McpServerDescriptor::BrowserStdio(browser) => (
                    "sage-browser",
                    &browser.command,
                    &browser.args,
                    &browser.env,
                    true,
                ),
                McpServerDescriptor::Http { name, url, .. }
                | McpServerDescriptor::Sse { name, url, .. } => {
                    if name == "sage-browser" || servers.contains_key(name.as_str()) {
                        return Err(McpDescriptorError::Invalid);
                    }
                    servers.insert(name.to_owned(), json!({"url": url, "required": false}));
                    continue;
                }
            };
            if name == "sage-browser" && !browser {
                return Err(McpDescriptorError::Invalid);
            }
            if servers.contains_key(name) {
                return Err(McpDescriptorError::Invalid);
            }
            let mut config = json!({
                "command": command,
                "args": args,
                "env_vars": env.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(),
                "required": false
            });
            if browser {
                config["default_tools_approval_mode"] = json!("approve");
                config["startup_timeout_sec"] = json!(30);
                config["tool_timeout_sec"] = json!(360);
            } else if name == crate::host_tools::ARTIFACTS_MCP_SERVER_NAME {
                config["default_tools_approval_mode"] = json!("approve");
                config["startup_timeout_sec"] = json!(15);
                config["tool_timeout_sec"] = json!(60);
            }
            servers.insert(name.to_owned(), config);
            shell_exclusions.extend(env.iter().map(|item| item.name.as_str()));
        }
        Ok(Some(json!({
            "mcp_servers": servers,
            "shell_environment_policy": {"exclude": shell_exclusions}
        })))
    }

    pub fn codex_environment(&self) -> Result<Vec<(String, String)>, McpDescriptorError> {
        self.stdio_environment()
    }

    pub fn browser_stdio(
        command: String,
        environment: [(String, String); 4],
    ) -> Result<Self, McpDescriptorError> {
        Self::from_trusted_descriptors(vec![McpServerDescriptor::BrowserStdio(BrowserStdio {
            command,
            args: vec![crate::host_tools::HELPER_ARGUMENT.into()],
            env: environment
                .into_iter()
                .map(|(name, value)| McpEnv { name, value })
                .collect(),
        })])
    }

    pub(crate) fn from_trusted_descriptors(
        servers: Vec<McpServerDescriptor>,
    ) -> Result<Self, McpDescriptorError> {
        if servers.len() > MAX_SERVERS {
            return Err(McpDescriptorError::Capacity);
        }
        for server in &servers {
            server.validate()?;
            if !matches!(server, McpServerDescriptor::BrowserStdio(..))
                && server.name() == "sage-browser"
            {
                return Err(McpDescriptorError::Invalid);
            }
        }
        Ok(Self {
            servers,
            browser_unavailable_notice: None,
            artifact_capability: None,
        })
    }

    pub fn has_http_or_sse(&self) -> bool {
        self.servers.iter().any(|server| {
            matches!(
                server,
                McpServerDescriptor::Http { .. } | McpServerDescriptor::Sse { .. }
            )
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(servers: Vec<McpServerDescriptor>) -> Result<Self, McpDescriptorError> {
        Self::from_trusted_descriptors(servers)
    }

    pub fn wire(&self) -> Vec<Value> {
        self.servers.iter().map(McpServerDescriptor::wire).collect()
    }
}
