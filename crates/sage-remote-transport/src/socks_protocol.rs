//! SOCKS5 address classification, public direct dialer, and wire handshake parsing.

use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::TransportError;

const SOCKS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

pub trait TunnelStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> TunnelStream for T {}
pub type BoxedTunnelStream = Box<dyn TunnelStream>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectTarget {
    Ip(IpAddr, u16),
    Domain(String, u16),
}

pub trait DirectPublicDialer: Send + Sync + 'static {
    fn dial_public(
        &self,
        target: DirectTarget,
    ) -> Pin<Box<dyn Future<Output = Result<BoxedTunnelStream, TransportError>> + Send + '_>>;
}

pub(crate) struct SystemDirectDialer;

impl DirectPublicDialer for SystemDirectDialer {
    fn dial_public(
        &self,
        target: DirectTarget,
    ) -> Pin<Box<dyn Future<Output = Result<BoxedTunnelStream, TransportError>> + Send + '_>> {
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = match target {
                DirectTarget::Ip(ip, port) => {
                    if is_blocked_direct_ip(ip) {
                        return Err(TransportError::Io(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "blocked target IP",
                        )));
                    }
                    vec![SocketAddr::new(ip, port)]
                }
                DirectTarget::Domain(host, port) => {
                    let resolved: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
                        .await
                        .map_err(TransportError::Io)?
                        .filter(|a| !is_blocked_direct_ip(a.ip()))
                        .collect();
                    if resolved.is_empty() {
                        return Err(TransportError::Io(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "domain resolved only to blocked addresses",
                        )));
                    }
                    resolved
                }
            };
            let mut last_err = None;
            for addr in addrs {
                match TcpStream::connect(addr).await {
                    Ok(stream) => return Ok(Box::new(stream) as BoxedTunnelStream),
                    Err(err) => last_err = Some(err),
                }
            }
            Err(TransportError::Io(last_err.unwrap_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::AddrNotAvailable, "no reachable address")
            })))
        })
    }
}

pub fn is_allowed_socks_target_host(host: &str) -> bool {
    let trimmed = host.trim().trim_start_matches('[').trim_end_matches(']');
    trimmed.eq_ignore_ascii_case("localhost")
        || matches!(
            trimmed.parse::<IpAddr>(),
            Ok(IpAddr::V4(v4)) if v4 == Ipv4Addr::LOCALHOST && !v4.is_link_local()
        )
        || matches!(trimmed.parse::<IpAddr>(), Ok(IpAddr::V6(v6)) if v6 == Ipv6Addr::LOCALHOST)
}

pub(crate) fn is_blocked_direct_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (v6.segments()[0] & 0xffc0) == 0xfe80
                || v6
                    .to_ipv4_mapped()
                    .is_some_and(|v4| is_blocked_direct_ip(IpAddr::V4(v4)))
        }
    }
}

pub(crate) enum SocksRoute {
    RemoteLoopback(u16),
    Direct(DirectTarget),
    Blocked,
}

async fn read_to(s: &mut TcpStream, buf: &mut [u8]) -> Result<(), ()> {
    tokio::time::timeout(SOCKS_HANDSHAKE_TIMEOUT, s.read_exact(buf))
        .await
        .map_err(|_| ())?
        .map(|_| ())
        .map_err(|_| ())
}

async fn read_exact(s: &mut TcpStream, buf: &mut [u8]) -> Result<(), ()> {
    s.read_exact(buf).await.map(|_| ()).map_err(|_| ())
}

pub(crate) async fn read_socks5_route(client: &mut TcpStream) -> Result<(SocksRoute, u16), ()> {
    let mut greeting = [0_u8; 2];
    read_to(client, &mut greeting).await?;
    if greeting[0] != 0x05 || greeting[1] == 0 {
        return Err(());
    }
    let mut methods = vec![0_u8; greeting[1] as usize];
    read_to(client, &mut methods).await?;
    if !methods.contains(&0x00) {
        let _ = client.write_all(&[0x05, 0xFF]).await;
        return Err(());
    }
    client.write_all(&[0x05, 0x00]).await.map_err(|_| ())?;

    let mut req_head = [0_u8; 4];
    read_to(client, &mut req_head).await?;
    if req_head[0] != 0x05 || req_head[1] != 0x01 || req_head[2] != 0x00 {
        let _ = write_socks_reply(client, 0x07, 0).await;
        return Err(());
    }

    let raw_target = match req_head[3] {
        0x01 => {
            let mut ip = [0_u8; 4];
            read_exact(client, &mut ip).await?;
            Ok(IpAddr::V4(Ipv4Addr::from(ip)))
        }
        0x03 => {
            let mut len = [0_u8; 1];
            read_exact(client, &mut len).await?;
            let mut domain = vec![0_u8; len[0] as usize];
            read_exact(client, &mut domain).await?;
            let host = std::str::from_utf8(&domain)
                .map_err(|_| ())?
                .trim()
                .to_owned();
            if host.is_empty() {
                let _ = write_socks_reply(client, 0x02, 0).await;
                return Err(());
            }
            Err(host)
        }
        0x04 => {
            let mut ip = [0_u8; 16];
            read_exact(client, &mut ip).await?;
            Ok(IpAddr::V6(Ipv6Addr::from(ip)))
        }
        _ => {
            let _ = write_socks_reply(client, 0x08, 0).await;
            return Err(());
        }
    };

    let mut port_bytes = [0_u8; 2];
    read_exact(client, &mut port_bytes).await?;
    let target_port = u16::from_be_bytes(port_bytes);
    if target_port == 0 {
        let _ = write_socks_reply(client, 0x02, 0).await;
        return Err(());
    }

    let route = match raw_target {
        Ok(ip)
            if ip == IpAddr::V4(Ipv4Addr::LOCALHOST) || ip == IpAddr::V6(Ipv6Addr::LOCALHOST) =>
        {
            SocksRoute::RemoteLoopback(target_port)
        }
        Ok(ip) if is_blocked_direct_ip(ip) => SocksRoute::Blocked,
        Ok(ip) => SocksRoute::Direct(DirectTarget::Ip(ip, target_port)),
        Err(host) if is_allowed_socks_target_host(&host) => SocksRoute::RemoteLoopback(target_port),
        Err(host) => {
            let trimmed = host.trim_start_matches('[').trim_end_matches(']');
            if let Ok(ip) = trimmed.parse::<IpAddr>() {
                if is_blocked_direct_ip(ip) {
                    SocksRoute::Blocked
                } else {
                    SocksRoute::Direct(DirectTarget::Ip(ip, target_port))
                }
            } else {
                SocksRoute::Direct(DirectTarget::Domain(host, target_port))
            }
        }
    };
    Ok((route, target_port))
}

pub(crate) async fn write_socks_reply(
    stream: &mut TcpStream,
    rep: u8,
    port: u16,
) -> std::io::Result<()> {
    let p = port.to_be_bytes();
    stream
        .write_all(&[0x05, rep, 0x00, 0x01, 127, 0, 0, 1, p[0], p[1]])
        .await?;
    stream.flush().await
}
