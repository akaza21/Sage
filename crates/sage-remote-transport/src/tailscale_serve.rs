//! Publishes a loopback port of this computer to its tailnet with `tailscale serve`.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use serde::Deserialize;
use url::Url;

use crate::tailscale_cli::run_tailscale;
use crate::tailscale_discovery::probe_tailscale_peers;
use crate::{TailscaleCliError, TransportError};

const SERVE_TIMEOUT: Duration = Duration::from_secs(10);
const PORT_CHECK_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    #[error("{0}")]
    Tailscale(TransportError),
    #[error(
        "HTTPS is off in your tailnet. Turn on HTTPS certificates at https://login.tailscale.com/admin/dns."
    )]
    HttpsOff,
    #[error("This computer has no name in your tailnet. Turn on MagicDNS in Tailscale.")]
    NoName,
    #[error(
        "Tailscale does not let your account change what it serves. On Linux, run `sudo tailscale set --operator=$USER` once."
    )]
    NotOperator,
    #[error("Another app already uses port {port} of your tailnet address. Choose another port.")]
    PortTaken { port: u16 },
}

impl From<TransportError> for ServeError {
    fn from(error: TransportError) -> Self {
        match error {
            TransportError::Tailscale {
                kind: TailscaleCliError::PermissionDenied,
            } => Self::NotOperator,
            error => Self::Tailscale(error),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum RouteHolder {
    Nobody,
    Ours,
    LoopbackPort(u16),
    AnotherApp,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct ServeConfig {
    #[serde(rename = "TCP")]
    tcp: HashMap<String, TcpRoute>,
    web: HashMap<String, WebRoute>,
    allow_funnel: HashMap<String, bool>,
    foreground: HashMap<String, ServeConfig>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct TcpRoute {
    #[serde(rename = "TCPForward")]
    forward: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct WebRoute {
    handlers: HashMap<String, WebHandler>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct WebHandler {
    proxy: String,
}

impl ServeConfig {
    fn holder(&self, https_port: u16, local_port: u16) -> RouteHolder {
        let on_port = |address: &str| address.ends_with(&format!(":{https_port}"));
        let is_public = |config: &Self| {
            let mut open = config.allow_funnel.iter();
            open.any(|(address, allowed)| *allowed && on_port(address))
        };
        let in_use = |config: &Self| {
            config.tcp.contains_key(&https_port.to_string())
                || config.web.keys().any(|address| on_port(address))
        };
        if is_public(self) || self.foreground.values().any(in_use) {
            return RouteHolder::AnotherApp;
        }
        let forwards = self.tcp.get(&https_port.to_string());
        if forwards.is_some_and(|route| !route.forward.is_empty()) {
            return RouteHolder::AnotherApp;
        }
        let mut handlers = (self.web.iter())
            .filter(|(address, _)| on_port(address))
            .flat_map(|(_, route)| &route.handlers);
        match (handlers.next(), handlers.next()) {
            (None, _) => RouteHolder::Nobody,
            (Some((path, handler)), None) if path == "/" => match loopback_port(&handler.proxy) {
                Some(port) if port == local_port => RouteHolder::Ours,
                Some(port) => RouteHolder::LoopbackPort(port),
                None => RouteHolder::AnotherApp,
            },
            _ => RouteHolder::AnotherApp,
        }
    }
}

fn loopback_port(proxy: &str) -> Option<u16> {
    let url = Url::parse(proxy).ok()?;
    let is_loopback = matches!(url.host_str(), Some("127.0.0.1" | "localhost"));
    is_loopback.then(|| url.port()).flatten()
}

/// Reads who answers `https_port` from the output of `tailscale serve status --json`.
pub fn parse_route_holder(
    status: &[u8],
    https_port: u16,
    local_port: u16,
) -> Result<RouteHolder, TransportError> {
    let config: ServeConfig =
        serde_json::from_slice(status).map_err(|_| TransportError::Tailscale {
            kind: TailscaleCliError::Unknown,
        })?;
    Ok(config.holder(https_port, local_port))
}

async fn route_holder(https_port: u16, local_port: u16) -> Result<RouteHolder, TransportError> {
    let status = run_tailscale(&["serve", "status", "--json"], SERVE_TIMEOUT).await?;
    parse_route_holder(&status, https_port, local_port)
}

async fn is_listening(port: u16) -> bool {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let connecting = tokio::net::TcpStream::connect(address);
    matches!(
        tokio::time::timeout(PORT_CHECK_TIMEOUT, connecting).await,
        Ok(Ok(_)) | Err(_)
    )
}

/// Sends `https_port` of this computer's tailnet name to `local_port`, unless another app has it.
/// A route to a port where nothing listens any more is replaced. Returns the address to pair with.
pub async fn publish(local_port: u16, https_port: u16) -> Result<String, ServeError> {
    let status = probe_tailscale_peers().await?;
    if !status.cap_https {
        return Err(ServeError::HttpsOff);
    }
    if status.self_dns_name.is_empty() {
        return Err(ServeError::NoName);
    }
    let is_taken = match route_holder(https_port, local_port).await? {
        RouteHolder::Ours => return Ok(address(&status.self_dns_name, https_port)),
        RouteHolder::Nobody => false,
        RouteHolder::LoopbackPort(port) => is_listening(port).await,
        RouteHolder::AnotherApp => true,
    };
    if is_taken {
        return Err(ServeError::PortTaken { port: https_port });
    }
    let https = format!("--https={https_port}");
    let target = format!("http://127.0.0.1:{local_port}");
    run_tailscale(&["serve", "--bg", &https, &target], SERVE_TIMEOUT).await?;
    Ok(address(&status.self_dns_name, https_port))
}

/// Removes the route of [`publish`]. A route that another app made meanwhile stays.
pub async fn unpublish(local_port: u16, https_port: u16) -> Result<(), ServeError> {
    if route_holder(https_port, local_port).await? == RouteHolder::Ours {
        let https = format!("--https={https_port}");
        run_tailscale(&["serve", &https, "--set-path=/", "off"], SERVE_TIMEOUT).await?;
    }
    Ok(())
}

fn address(dns_name: &str, https_port: u16) -> String {
    match https_port {
        443 => format!("wss://{dns_name}"),
        port => format!("wss://{dns_name}:{port}"),
    }
}
