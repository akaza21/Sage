//! Tailscale Serve `wss://` transport, 10-minute pairing exchange, `401` ->
//! terminal `AuthExpired` (`#55632`), and independent HTTPS attachment uploads.

use std::sync::Arc;

use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use sage_host_protocol::codec::{
    CodecError, FramePartAssembler, decode_frame_bytes, split_frame_parts, validate_frame_len,
};
use sage_host_protocol::frame::{MAX_UPLOAD_FRAME_BYTES, SOCKET_FRAME_PART_BYTES, WireFrame};
use sage_host_protocol::id::{HostInstanceId, RemoteArch, RemoteOsKind};
use sage_host_protocol::route::HostConnectError;
use serde::Deserialize;
use tokio::net::TcpStream as TokioTcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};

use crate::TransportError;
use crate::session_wire::{BoxFuture, FrameReader, FrameWriter};
use crate::tailscale_creds::{to_https_endpoint, to_wss_base, to_wss_endpoint};
use crate::tailscale_discovery::{
    TailscaleStatus, probe_tailscale_peers, verify_tailscale_serve_target,
};
use crate::tailscale_http::{build_rustls_config, https_post};

pub use crate::tailscale_creds::{
    CredentialStore, PairedHostCredential, TlsClientOptions, cred_store_dir, enforce_wss_url,
};

const ATTACHMENT_CHUNK_BYTES: usize = 48 * 1024;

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
        verify_tailscale_serve_target(&status, Some(expected_tailnet), None)?;
        status.tailnet_name
    } else if tls.connect_addr.is_none() {
        if let Ok(status) = probe_tailscale_peers().await {
            verify_tailscale_serve_target(&status, None, None)?;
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
    let resp_bytes = https_post(endpoint, None, "application/json", &[], body, tls.clone()).await?;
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
    .await?;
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
    let chunks: Vec<&[u8]> = bytes.chunks(ATTACHMENT_CHUNK_BYTES).collect();
    let total = chunks.len();
    for (idx, chunk) in chunks.into_iter().enumerate() {
        let headers = [
            ("X-Sage-Upload-Id".to_owned(), upload_id.to_owned()),
            ("X-Sage-Chunk-Index".to_owned(), idx.to_string()),
            ("X-Sage-Total-Chunks".to_owned(), total.to_string()),
            ("X-Sage-Media-Type".to_owned(), media_type.to_owned()),
        ];
        let resp = https_post(
            endpoint.clone(),
            Some(bearer),
            media_type,
            &headers,
            chunk.to_vec(),
            tls.clone(),
        )
        .await?;
        let parsed: AttachmentWireResponse =
            serde_json::from_slice(&resp).map_err(|e| TransportError::Tls {
                detail: e.to_string(),
            })?;
        if idx + 1 == total && !parsed.complete {
            return Err(TransportError::Tls {
                detail: "attachment upload incomplete after final chunk".into(),
            });
        }
    }
    Ok(())
}

pub struct TailscaleWssReader(SplitStream<WebSocketStream<MaybeTlsStream<TokioTcpStream>>>);
pub struct TailscaleWssWriter(SplitSink<WebSocketStream<MaybeTlsStream<TokioTcpStream>>, Message>);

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
            verify_tailscale_serve_target(&status, Some(expected_tailnet), None)?;
        }
        let (r, w) = Self::connect(wss_url, token, tls).await?;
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
        verify_tailscale_serve_target(status, pinned_tailnet, None)?;
        let (r, w) = Self::connect(wss_url, token, tls).await?;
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
        Ok((TailscaleWssReader(stream_half), TailscaleWssWriter(sink)))
    }
}

impl TailscaleWssReader {
    pub async fn read_frame(
        &mut self,
        assembler: &mut FramePartAssembler,
    ) -> Result<Option<WireFrame>, TransportError> {
        loop {
            match self.0.next().await {
                Some(Ok(Message::Text(text))) => {
                    let Some(completed) = assembler.push_part(text.as_bytes())? else {
                        continue;
                    };
                    let frame = decode_frame_bytes(&completed, MAX_UPLOAD_FRAME_BYTES)?;
                    validate_frame_len(
                        u32::try_from(completed.len()).unwrap_or(u32::MAX),
                        frame.max_frame_bytes(),
                    )?;
                    return Ok(Some(frame));
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                Some(Ok(Message::Close(_))) | None => {
                    return if assembler.is_in_progress() {
                        Err(CodecError::Truncated.into())
                    } else {
                        Ok(None)
                    };
                }
                Some(Ok(Message::Binary(_) | Message::Frame(_))) => {
                    return Err(CodecError::InvalidFramePart.into());
                }
                Some(Err(err)) => return Err(map_ws_err(err)),
            }
        }
    }
}

impl TailscaleWssWriter {
    pub async fn write_frame(
        &mut self,
        frame: &WireFrame,
        allow_48k_parts: bool,
    ) -> Result<(), TransportError> {
        let json = serde_json::to_string(frame).map_err(|e| CodecError::Serialization {
            message: e.to_string(),
        })?;
        let max_bytes = frame.max_frame_bytes();
        if json.len() > max_bytes {
            return Err(CodecError::FrameTooLarge {
                len: json.len(),
                max_bytes,
            }
            .into());
        }
        if allow_48k_parts && json.len() > SOCKET_FRAME_PART_BYTES {
            for part in split_frame_parts(&json)? {
                let text = String::from_utf8(part).map_err(|_| CodecError::InvalidUtf8)?;
                self.0
                    .send(Message::Text(text.into()))
                    .await
                    .map_err(map_ws_err)?;
            }
        } else {
            self.0
                .send(Message::Text(json.into()))
                .await
                .map_err(map_ws_err)?;
        }
        Ok(())
    }
}

impl FrameReader for TailscaleWssReader {
    fn read_frame<'a>(
        &'a mut self,
        assembler: &'a mut FramePartAssembler,
    ) -> BoxFuture<'a, Result<Option<WireFrame>, TransportError>> {
        Box::pin(TailscaleWssReader::read_frame(self, assembler))
    }
}

impl FrameWriter for TailscaleWssWriter {
    fn write_frame<'a>(
        &'a mut self,
        frame: &'a WireFrame,
        allow_48k_parts: bool,
    ) -> BoxFuture<'a, Result<(), TransportError>> {
        Box::pin(TailscaleWssWriter::write_frame(
            self,
            frame,
            allow_48k_parts,
        ))
    }
}

fn map_ws_err(err: tokio_tungstenite::tungstenite::Error) -> TransportError {
    if let tokio_tungstenite::tungstenite::Error::Http(resp) = &err
        && resp.status().as_u16() == 401
    {
        return TransportError::Connect(HostConnectError::AuthExpired);
    }
    TransportError::Tls {
        detail: err.to_string(),
    }
}
