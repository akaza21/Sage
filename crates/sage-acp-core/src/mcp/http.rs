//! HTTP and SSE MCP server descriptor validation and header redaction.

use std::{
    fmt,
    net::{Ipv4Addr, Ipv6Addr},
};

use url::{Host, Url};

use super::{McpDescriptorError, valid_text};

pub(crate) const MAX_HEADERS: usize = 16;
const MAX_URL_BYTES: usize = 2_048;
const MAX_HEADER_NAME: usize = 128;
const MAX_HEADER_VALUE: usize = 4_096;

#[derive(Clone, PartialEq, Eq)]
pub struct McpHeader {
    name: String,
    value: String,
}

impl McpHeader {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn value(&self) -> &str {
        &self.value
    }
}

impl fmt::Debug for McpHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpHeader")
            .field("name", &self.name)
            .field("value", &"[redacted]")
            .finish()
    }
}

pub(super) fn validate_http_descriptor(
    url: &str,
    headers: &[McpHeader],
) -> Result<(), McpDescriptorError> {
    if !valid_text(url, MAX_URL_BYTES) {
        return Err(McpDescriptorError::Invalid);
    }
    let parsed = Url::parse(url).map_err(|_| McpDescriptorError::Invalid)?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(McpDescriptorError::Invalid);
    }
    let host = parsed.host().ok_or(McpDescriptorError::Invalid)?;
    let is_this_computer = match host {
        Host::Ipv4(ip) => ip == Ipv4Addr::LOCALHOST,
        Host::Ipv6(ip) => ip == Ipv6Addr::LOCALHOST,
        Host::Domain(_) => false,
    };
    if parsed.scheme() != "https" && !(parsed.scheme() == "http" && is_this_computer) {
        return Err(McpDescriptorError::Invalid);
    }
    if headers.len() > MAX_HEADERS {
        return Err(McpDescriptorError::Capacity);
    }
    if headers.iter().any(|header| {
        !valid_header_name(&header.name) || !valid_text(&header.value, MAX_HEADER_VALUE)
    }) {
        return Err(McpDescriptorError::Invalid);
    }
    Ok(())
}

fn valid_header_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_HEADER_NAME
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
}
