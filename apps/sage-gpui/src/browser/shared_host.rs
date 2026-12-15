//! Shared headless Chromium/Edge process host for multi-tab standard browsing (`B1`).
//!
//! All standard (non-sandbox) browser tabs share one headless Chromium process and profile
//! directory so cookies and sessions persist across tabs while each tab owns an independent
//! CDP page target (`PUT /json/new?about:blank` with `GET` fallback). Dropping a tab closes
//! only its page target; dropping the last live tab terminates the shared process (`0 MB idle`).

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use serde_json::Value;

use super::cdp_ws::parse_loopback_ws_url;
use super::chromium_launch::{
    HTTP_TIMEOUT, LaunchedTarget, MAX_TARGETS_BYTES, spawn_headless_target,
};

pub(super) struct SharedBrowserHost {
    addr: SocketAddr,
    host_hdr: String,
    _target: Mutex<LaunchedTarget>,
}

impl SharedBrowserHost {
    fn is_alive(&self) -> bool {
        let mut guard = self
            ._target
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.child.try_wait().ok().flatten().is_none()
    }

    fn create_page_target(&self) -> Result<(String, String), String> {
        for method in ["PUT", "GET"] {
            let req = format!(
                "{method} /json/new?about:blank HTTP/1.1\r\nHost: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                self.host_hdr
            );
            let Some(resp) = self.http_request(&req) else {
                continue;
            };
            if let Some((id, ws)) = parse_created_target(&resp)
                && let Ok((page_addr, _, _)) = parse_loopback_ws_url(&ws)
                && page_addr == self.addr
            {
                return Ok((id, ws));
            }
        }
        Err("Failed to create a new Chromium page target on shared browser host".to_owned())
    }

    fn close_page_target(&self, target_id: &str) {
        if target_id.is_empty()
            || !target_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return;
        }
        let req = format!(
            "GET /json/close/{target_id} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            self.host_hdr
        );
        let _ = self.http_request(&req);
    }

    fn http_request(&self, req: &str) -> Option<String> {
        let mut stream = TcpStream::connect_timeout(&self.addr, HTTP_TIMEOUT).ok()?;
        let _ = stream.set_read_timeout(Some(HTTP_TIMEOUT));
        let _ = stream.set_write_timeout(Some(HTTP_TIMEOUT));
        stream.write_all(req.as_bytes()).ok()?;
        let mut buf = Vec::new();
        let _ = stream.take(MAX_TARGETS_BYTES as u64).read_to_end(&mut buf);
        Some(String::from_utf8_lossy(&buf).into_owned())
    }
}

fn parse_created_target(http_response: &str) -> Option<(String, String)> {
    let body = http_response.split_once("\r\n\r\n")?.1.trim();
    let (start, end) = (body.find('{')?, body.rfind('}')?);
    let target = serde_json::from_str::<Value>(&body[start..=end]).ok()?;
    let id = target.get("id")?.as_str()?.to_owned();
    let ws = target.get("webSocketDebuggerUrl")?.as_str()?.to_owned();
    (!id.is_empty() && !ws.is_empty()).then_some((id, ws))
}

static SHARED_HOST: OnceLock<Mutex<Weak<SharedBrowserHost>>> = OnceLock::new();

fn shared_host_slot() -> &'static Mutex<Weak<SharedBrowserHost>> {
    SHARED_HOST.get_or_init(|| Mutex::new(Weak::new()))
}

pub(super) enum BrowserTargetHandle {
    Isolated(LaunchedTarget),
    SharedTab {
        host: Arc<SharedBrowserHost>,
        target_id: String,
        page_ws: String,
    },
}

impl BrowserTargetHandle {
    pub(super) fn page_ws(&self) -> &str {
        match self {
            Self::Isolated(t) => &t.page_ws,
            Self::SharedTab { page_ws, .. } => page_ws,
        }
    }
}

impl Drop for BrowserTargetHandle {
    fn drop(&mut self) {
        if let Self::SharedTab {
            host, target_id, ..
        } = self
        {
            host.close_page_target(target_id);
        }
    }
}

/// Acquires a CDP page target: isolated process for HTML artifact sandboxes, or a fresh
/// independent page target on the single shared Chromium profile for standard browser tabs.
pub(super) fn acquire_browser_target(
    binary: &Path,
    width: u32,
    height: u32,
    artifact_sandbox_allowed_url: Option<&str>,
) -> Result<BrowserTargetHandle, String> {
    if artifact_sandbox_allowed_url.is_some() {
        let target = spawn_headless_target(binary, width, height, artifact_sandbox_allowed_url)?;
        return Ok(BrowserTargetHandle::Isolated(target));
    }
    let mut slot = shared_host_slot()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(host) = slot.upgrade()
        && host.is_alive()
        && let Ok((target_id, page_ws)) = host.create_page_target()
    {
        return Ok(BrowserTargetHandle::SharedTab {
            host,
            target_id,
            page_ws,
        });
    }
    let target = spawn_headless_target(binary, width, height, None)?;
    let (addr, host_hdr, _) = parse_loopback_ws_url(&target.browser_ws)?;
    let host = Arc::new(SharedBrowserHost {
        addr,
        host_hdr,
        _target: Mutex::new(target),
    });
    let (target_id, page_ws) = host.create_page_target()?;
    *slot = Arc::downgrade(&host);
    Ok(BrowserTargetHandle::SharedTab {
        host,
        target_id,
        page_ws,
    })
}
