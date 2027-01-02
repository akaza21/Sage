//! Tailscale Serve `wss://` transport, 10-minute pairing exchange, `401` ->
//! terminal `AuthExpired` (`#55632`), and independent HTTPS attachment uploads.

use std::sync::Arc;

use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use sage_host_protocol::frame::MAX_UPLOAD_FRAME_BYTES;
use sage_host_protocol::id::{HostInstanceId, RemoteArch, RemoteOsKind};
use sage_host_protocol::route::HostConnectError;
use sage_host_protocol::rpc::{
    BATCH_PROMPT_ATTACHMENT_CHUNK_BYTES, MAX_CONCURRENT_ATTACHMENT_CHUNKS,
};
use serde::Deserialize;
use tokio::net::TcpStream as TokioTcpStream;
use tokio_tungstenite::Connector;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::TransportError;
use crate::session_wire::{FrameReader, FrameWriter};
use crate::tailscale_creds::{to_https_endpoint, to_wss_base, to_wss_endpoint};
use crate::tailscale_discovery::{
    TailscaleStatus, invalidate_tailscale_discovery_cache, probe_tailscale_peers,
    verify_tailscale_serve_target,
};
use crate::tailscale_http::{build_rustls_config, https_post};
use crate::tailscale_wss_frame::map_ws_err;

pub use crate::tailscale_creds::{
    CredentialStore, PairedHostCredential, TlsClientOptions, cred_store_dir, enforce_wss_url,
};
pub use crate::tailscale_wss_frame::{TailscaleWssReader, TailscaleWssWriter};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairWireResponse {
    token: String,
    host_id: HostInstanceId,
    host_name: String,
    os: RemoteOsKind,
    arch: RemoteArch,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WsTicketResponse {
    ticket: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttachmentWireResponse {
    complete: bool,
}

fn should_invalidate_discovery(err: &TransportError) -> bool {
    matches!(
        err,
        TransportError::Tailscale { .. }
            | TransportError::Connect(HostConnectError::AuthExpired | HostConnectError::AuthFailed)
            | TransportError::HttpStatus {
                status: 401 | 403,
                ..
            }
            | TransportError::Tls { .. }
            | TransportError::Io(_)
            | TransportError::Timeout
    )
}

pub async fn pair_with_host(
    wss_url: &str,
    code: &str,
    label: &str,
    store: &CredentialStore,
    tls: &TlsClientOptions,
) -> Result<PairedHostCredential, TransportError> {
    pair_with_host_pinned(wss_url, code, label, None, store, tls).await
}

pub async fn pair_with_host_pinned(
    wss_url: &str,
    code: &str,
    label: &str,
    pinned_tailnet: Option<&str>,
    store: &CredentialStore,
    tls: &TlsClientOptions,
) -> Result<PairedHostCredential, TransportError> {
    let endpoint = to_https_endpoint(wss_url, "/sage/v1/pair", None)?;
    let discovered_tailnet = if let Some(expected_tailnet) = pinned_tailnet {
        let status = probe_tailscale_peers().await?;
        if let Err(err) = verify_tailscale_serve_target(&status, Some(expected_tailnet), None) {
            invalidate_tailscale_discovery_cache();
            return Err(err);
        }
        status.tailnet_name
    } else if tls.connect_addr.is_none() {
        if let Ok(status) = probe_tailscale_peers().await {
            if let Err(err) = verify_tailscale_serve_target(&status, None, None) {
                invalidate_tailscale_discovery_cache();
                return Err(err);
            }
            status.tailnet_name
        } else {
            None
        }
    } else {
        None
    };
    let body = serde_json::to_vec(&serde_json::json!({
        "code": code.trim(),
        "label": label,
    }))
    .map_err(|e| TransportError::InvalidUrl {
        reason: e.to_string(),
    })?;
    let resp_bytes = https_post(endpoint, None, "application/json", &[], body, tls.clone())
        .await
        .inspect_err(|err| {
            if should_invalidate_discovery(err) {
                invalidate_tailscale_discovery_cache();
            }
        })?;
    let parsed: PairWireResponse =
        serde_json::from_slice(&resp_bytes).map_err(|e| TransportError::Tls {
            detail: e.to_string(),
        })?;
    let cred = PairedHostCredential {
        host_id: parsed.host_id,
        wss_url: to_wss_base(wss_url)?,
        host_name: parsed.host_name,
        os: parsed.os,
        arch: parsed.arch,
        token: parsed.token,
        tailnet_name: discovered_tailnet,
    };
    store.save(&cred)?;
    Ok(cred)
}

pub async fn mint_ws_ticket(
    wss_url: &str,
    paired_token: &str,
    tls: &TlsClientOptions,
) -> Result<String, TransportError> {
    let endpoint = to_https_endpoint(wss_url, "/sage/v1/ws-ticket", None)?;
    let resp_bytes = https_post(
        endpoint,
        Some(paired_token),
        "application/json",
        &[],
        b"{}".to_vec(),
        tls.clone(),
    )
    .await
    .inspect_err(|err| {
        if should_invalidate_discovery(err) {
            invalidate_tailscale_discovery_cache();
        }
    })?;
    let parsed: WsTicketResponse =
        serde_json::from_slice(&resp_bytes).map_err(|e| TransportError::Tls {
            detail: e.to_string(),
        })?;
    Ok(parsed.ticket)
}

pub async fn upload_prompt_attachment(
    wss_url: &str,
    bearer: &str,
    upload_id: &str,
    media_type: &str,
    bytes: &[u8],
    tls: &TlsClientOptions,
) -> Result<(), TransportError> {
    if bytes.is_empty() || bytes.len() > MAX_UPLOAD_FRAME_BYTES {
        return Err(TransportError::CapacityExceeded {
            max: MAX_UPLOAD_FRAME_BYTES,
        });
    }
    let endpoint = to_https_endpoint(wss_url, "/sage/v1/attachments", None)?;
    let chunks: Vec<&[u8]> = bytes.chunks(BATCH_PROMPT_ATTACHMENT_CHUNK_BYTES).collect();
    let total = chunks.len();
    let mut iter = chunks.into_iter().enumerate();
    let mut in_flight = FuturesUnordered::new();
    let mut any_complete = false;

    loop {
        while in_flight.len() < MAX_CONCURRENT_ATTACHMENT_CHUNKS
            && let Some((idx, chunk)) = iter.next()
        {
            let endpoint_c = endpoint.clone();
            let bearer_c = bearer.to_owned();
            let media_c = media_type.to_owned();
            let tls_c = tls.clone();
            let headers = [
                ("X-Sage-Upload-Id".to_owned(), upload_id.to_owned()),
                ("X-Sage-Chunk-Index".to_owned(), idx.to_string()),
                ("X-Sage-Total-Chunks".to_owned(), total.to_string()),
                ("X-Sage-Media-Type".to_owned(), media_type.to_owned()),
            ];
            let payload = chunk.to_vec();
            in_flight.push(async move {
                let resp = https_post(
                    endpoint_c,
                    Some(&bearer_c),
                    &media_c,
                    &headers,
                    payload,
                    tls_c,
                )
                .await?;
                let parsed: AttachmentWireResponse =
                    serde_json::from_slice(&resp).map_err(|e| TransportError::Tls {
                        detail: e.to_string(),
                    })?;
                Ok::<bool, TransportError>(parsed.complete)
            });
        }
        let Some(res) = in_flight.next().await else {
            break;
        };
        if res? {
            any_complete = true;
        }
    }

    if !any_complete {
        return Err(TransportError::Tls {
            detail: "attachment upload incomplete after all chunks".into(),
        });
    }
    Ok(())
}

pub struct TailscaleWssTransport;

impl TailscaleWssTransport {
    pub async fn connect_pinned(
        wss_url: &str,
        token: &str,
        pinned_tailnet: Option<&str>,
        tls: &TlsClientOptions,
    ) -> Result<(Box<dyn FrameReader>, Box<dyn FrameWriter>), TransportError> {
        enforce_wss_url(wss_url)?;
        if let Some(expected_tailnet) = pinned_tailnet {
            let status = probe_tailscale_peers().await?;
            if let Err(err) = verify_tailscale_serve_target(&status, Some(expected_tailnet), None) {
                invalidate_tailscale_discovery_cache();
                return Err(err);
            }
        }
        let (r, w) = Self::connect(wss_url, token, tls)
            .await
            .inspect_err(|err| {
                if should_invalidate_discovery(err) {
                    invalidate_tailscale_discovery_cache();
                }
            })?;
        Ok((Box::new(r), Box::new(w)))
    }

    pub async fn connect_with_verified_status(
        wss_url: &str,
        token: &str,
        status: &TailscaleStatus,
        pinned_tailnet: Option<&str>,
        tls: &TlsClientOptions,
    ) -> Result<(Box<dyn FrameReader>, Box<dyn FrameWriter>), TransportError> {
        enforce_wss_url(wss_url)?;
        if let Err(err) = verify_tailscale_serve_target(status, pinned_tailnet, None) {
            invalidate_tailscale_discovery_cache();
            return Err(err);
        }
        let (r, w) = Self::connect(wss_url, token, tls)
            .await
            .inspect_err(|err| {
                if should_invalidate_discovery(err) {
                    invalidate_tailscale_discovery_cache();
                }
            })?;
        Ok((Box::new(r), Box::new(w)))
    }

    pub async fn connect(
        wss_url: &str,
        paired_token: &str,
        tls: &TlsClientOptions,
    ) -> Result<(TailscaleWssReader, TailscaleWssWriter), TransportError> {
        let ticket = mint_ws_ticket(wss_url, paired_token, tls).await?;
        let ws_url = to_wss_endpoint(wss_url, "/sage/v1/ws", &ticket)?;
        let mut ws_config = WebSocketConfig::default();
        ws_config.max_message_size = Some(MAX_UPLOAD_FRAME_BYTES + 64 * 1024);
        ws_config.max_frame_size = Some(MAX_UPLOAD_FRAME_BYTES + 64 * 1024);

        let stream = match (tls.connect_addr, tls.custom_roots.as_ref()) {
            (Some(addr), Some(roots)) => {
                let tcp = TokioTcpStream::connect(addr).await?;
                let cfg = build_rustls_config(Arc::clone(roots))?;
                let (ws, _) = tokio_tungstenite::client_async_tls_with_config(
                    ws_url.as_str(),
                    tcp,
                    Some(ws_config),
                    Some(Connector::Rustls(cfg)),
                )
                .await
                .map_err(map_ws_err)?;
                ws
            }
            (None, Some(roots)) => {
                let cfg = build_rustls_config(Arc::clone(roots))?;
                let (ws, _) = tokio_tungstenite::connect_async_tls_with_config(
                    ws_url.as_str(),
                    Some(ws_config),
                    false,
                    Some(Connector::Rustls(cfg)),
                )
                .await
                .map_err(map_ws_err)?;
                ws
            }
            (Some(addr), None) => {
                let tcp = TokioTcpStream::connect(addr).await?;
                let (ws, _) = tokio_tungstenite::client_async_tls_with_config(
                    ws_url.as_str(),
                    tcp,
                    Some(ws_config),
                    None,
                )
                .await
                .map_err(map_ws_err)?;
                ws
            }
            (None, None) => {
                let (ws, _) = tokio_tungstenite::connect_async_with_config(
                    ws_url.as_str(),
                    Some(ws_config),
                    false,
                )
                .await
                .map_err(map_ws_err)?;
                ws
            }
        };

        let (sink, stream_half) = stream.split();
        Ok((
            TailscaleWssReader(stream_half),
            TailscaleWssWriter {
                sink,
                scratch: String::new(),
            },
        ))
    }
}
