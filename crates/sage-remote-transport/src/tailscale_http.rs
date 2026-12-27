//! Bounded HTTPS POST helpers (ureq + rustls) for Tailscale Serve V2.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::ServerName;
use sage_host_protocol::route::HostConnectError;
use url::Url;

use crate::TransportError;
use crate::tailscale_creds::TlsClientOptions;

const HTTP_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_HTTP_RESP_BYTES: usize = 256 * 1024;

pub(crate) fn build_rustls_config(
    roots: Arc<rustls::RootCertStore>,
) -> Result<Arc<rustls::ClientConfig>, TransportError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| TransportError::Tls {
            detail: e.to_string(),
        })?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(cfg))
}

pub(crate) async fn https_post(
    url: Url,
    bearer: Option<&str>,
    content_type: &str,
    extra_headers: &[(String, String)],
    body: Vec<u8>,
    tls: TlsClientOptions,
) -> Result<Vec<u8>, TransportError> {
    let bearer_owned = bearer.map(str::to_owned);
    let ct_owned = content_type.to_owned();
    let headers_owned = extra_headers.to_vec();
    tokio::task::spawn_blocking(move || {
        if tls.connect_addr.is_some() || tls.custom_roots.is_some() {
            https_post_rustls(
                &url,
                bearer_owned.as_deref(),
                &ct_owned,
                &headers_owned,
                &body,
                &tls,
            )
        } else {
            https_post_ureq(
                &url,
                bearer_owned.as_deref(),
                &ct_owned,
                &headers_owned,
                &body,
            )
        }
    })
    .await
    .map_err(|_| TransportError::Closed)?
}

fn https_post_ureq(
    url: &Url,
    bearer: Option<&str>,
    content_type: &str,
    extra_headers: &[(String, String)],
    body: &[u8],
) -> Result<Vec<u8>, TransportError> {
    let cfg = ureq::Agent::config_builder()
        .timeout_global(Some(HTTP_TIMEOUT))
        .http_status_as_error(false)
        .build();
    let agent: ureq::Agent = cfg.into();
    let mut req = agent
        .post(url.as_str())
        .header("Content-Type", content_type);
    if let Some(tok) = bearer {
        req = req.header("Authorization", &format!("Bearer {tok}"));
    }
    for (k, v) in extra_headers {
        req = req.header(k.as_str(), v.as_str());
    }
    let mut resp = req.send(body).map_err(|e| TransportError::Tls {
        detail: e.to_string(),
    })?;
    let status = resp.status().as_u16();
    let bytes = resp
        .body_mut()
        .with_config()
        .limit(MAX_HTTP_RESP_BYTES as u64)
        .read_to_vec()
        .map_err(|e| TransportError::Tls {
            detail: e.to_string(),
        })?;
    map_http_status(status, bytes)
}

fn https_post_rustls(
    url: &Url,
    bearer: Option<&str>,
    content_type: &str,
    extra_headers: &[(String, String)],
    body: &[u8],
    tls: &TlsClientOptions,
) -> Result<Vec<u8>, TransportError> {
    let host = url.host_str().ok_or_else(|| TransportError::InvalidUrl {
        reason: "missing host".into(),
    })?;
    let port = url.port_or_known_default().unwrap_or(443);
    let addr: SocketAddr = match tls.connect_addr {
        Some(a) => a,
        None => std::net::ToSocketAddrs::to_socket_addrs(&(host, port))?
            .next()
            .ok_or(TransportError::Closed)?,
    };
    let roots = tls
        .custom_roots
        .clone()
        .unwrap_or_else(|| Arc::new(rustls::RootCertStore::empty()));
    let cfg = build_rustls_config(roots)?;
    let server_name = ServerName::try_from(host.to_owned()).map_err(|e| TransportError::Tls {
        detail: e.to_string(),
    })?;
    let conn =
        rustls::ClientConnection::new(cfg, server_name).map_err(|e| TransportError::Tls {
            detail: e.to_string(),
        })?;
    let tcp = TcpStream::connect_timeout(&addr, HTTP_TIMEOUT)?;
    let _ = tcp.set_read_timeout(Some(HTTP_TIMEOUT));
    let _ = tcp.set_write_timeout(Some(HTTP_TIMEOUT));
    let mut tls_stream = rustls::StreamOwned::new(conn, tcp);

    let path_and_query = match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_owned(),
    };
    let mut req = format!(
        "POST {path_and_query} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(tok) = bearer {
        req.push_str(&format!("Authorization: Bearer {tok}\r\n"));
    }
    for (k, v) in extra_headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    tls_stream.write_all(req.as_bytes())?;
    tls_stream.write_all(body)?;
    tls_stream.flush()?;

    let mut raw = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        match tls_stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if raw.len() + n > MAX_HTTP_RESP_BYTES + 8192 {
                    return Err(TransportError::CapacityExceeded {
                        max: MAX_HTTP_RESP_BYTES,
                    });
                }
                raw.extend_from_slice(&chunk[..n]);
            }
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(err) => return Err(err.into()),
        }
    }
    let sep = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| TransportError::Tls {
            detail: "malformed HTTP response".into(),
        })?;
    let head = std::str::from_utf8(&raw[..sep]).map_err(|_| TransportError::Tls {
        detail: "non-utf8 HTTP head".into(),
    })?;
    let status: u16 = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| TransportError::Tls {
            detail: "missing HTTP status".into(),
        })?;
    map_http_status(status, raw[sep + 4..].to_vec())
}

fn map_http_status(status: u16, body: Vec<u8>) -> Result<Vec<u8>, TransportError> {
    if status == 401 {
        return Err(TransportError::Connect(HostConnectError::AuthExpired));
    }
    if !(200..300).contains(&status) {
        return Err(TransportError::HttpStatus {
            status,
            reason: String::from_utf8_lossy(&body).into_owned(),
        });
    }
    Ok(body)
}
