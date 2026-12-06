//! HTTP and SSE MCP server descriptor validation, header redaction, and ACP
//! wire serialization.

use std::{
    fmt,
    net::{Ipv4Addr, Ipv6Addr},
};

use serde_json::{Value, json};
use url::{Host, Url};

use super::McpDescriptorError;

pub(crate) const MAX_HEADERS: usize = 16;
const MAX_URL_BYTES: usize = 2_048;
const MAX_HEADER_NAME: usize = 128;
const MAX_HEADER_VALUE: usize = 4_096;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct McpHeader {
    name: String,
    value: String,
}

impl McpHeader {
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "constructed when HTTP/SSE MCP server headers are attached"
        )
    )]
    pub(crate) fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
        }
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn value(&self) -> &str {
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
    if url.is_empty() || url.len() > MAX_URL_BYTES || url.chars().any(char::is_control) {
        return Err(McpDescriptorError::Invalid);
    }
    let parsed = Url::parse(url).map_err(|_| McpDescriptorError::Invalid)?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(McpDescriptorError::Invalid);
    }
    let host = parsed.host().ok_or(McpDescriptorError::Invalid)?;
    match parsed.scheme() {
        "https" => {}
        "http" => {
            let is_loopback = matches!(
                host,
                Host::Ipv4(ip) if ip == Ipv4Addr::LOCALHOST
            ) || matches!(
                host,
                Host::Ipv6(ip) if ip == Ipv6Addr::LOCALHOST
            );
            if !is_loopback {
                return Err(McpDescriptorError::Invalid);
            }
        }
        _ => return Err(McpDescriptorError::Invalid),
    }
    if headers.len() > MAX_HEADERS {
        return Err(McpDescriptorError::Capacity);
    }
    if headers
        .iter()
        .any(|header| !valid_header_name(&header.name) || !valid_header_value(&header.value))
    {
        return Err(McpDescriptorError::Invalid);
    }
    Ok(())
}

pub(super) fn wire_http_server(
    transport: &str,
    name: &str,
    url: &str,
    headers: &[McpHeader],
) -> Value {
    json!({
        "type": transport,
        "name": name,
        "url": url,
        "headers": headers
            .iter()
            .map(|item| json!({"name": item.name(), "value": item.value()}))
            .collect::<Vec<_>>(),
    })
}

fn valid_header_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_HEADER_NAME
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

fn valid_header_value(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_HEADER_VALUE && !value.chars().any(char::is_control)
}
