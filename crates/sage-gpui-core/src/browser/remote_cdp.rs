//! Remote CDP transport bridge (`CdpPipeBus` -> `sage_browser::CdpTransport`) for Remote Browser MCP.

use std::collections::HashMap;
use std::hash::{Hash as _, Hasher as _};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use gpui::Context;
use sage_browser::{
    BrowserAction, BrowserCommand, BrowserFailure, BrowserRequest, BrowserScope, CdpPort,
    CdpTransport, DevtoolsCapability, DiagnosticRings, DocumentStamp, ElementHandle, FillSecret,
    TransportSettled, ViewportRegion, WaitCondition, clear_highlight, dispatch,
};
use sage_host_protocol::event::{HostBrowserAction, HostBrowserCommand, HostWaitCondition};
use sage_host_protocol::rpc::{HostBrowserFailure, HostBrowserResultData};
use serde_json::{Value, json};

use super::BrowserPane;
use super::cdp_pipe::CdpPipeBus;
use super::cdp_wire::lock;

const MAX_CACHED_SESSIONS: usize = 32;
const STAMP_TIMEOUT: Duration = Duration::from_secs(2);

struct CachedSessionCap {
    bus: Arc<CdpPipeBus>,
    diagnostics: Arc<Mutex<DiagnosticRings>>,
    cap: Option<(BrowserScope, DevtoolsCapability<CdpPort<PipeCdpTransport>>)>,
}

fn session_caps_map() -> &'static Mutex<HashMap<String, Arc<Mutex<CachedSessionCap>>>> {
    static CAPS: OnceLock<Mutex<HashMap<String, Arc<Mutex<CachedSessionCap>>>>> = OnceLock::new();
    CAPS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Clone)]
pub(crate) struct RemoteCdpHandle {
    bus: Arc<CdpPipeBus>,
    session_id: String,
}

impl RemoteCdpHandle {
    pub(super) fn new(bus: Arc<CdpPipeBus>, session_id: String) -> Self {
        Self { bus, session_id }
    }

    pub(super) fn clear_highlight(&self) {
        if !self.bus.is_closed() {
            clear_highlight(&PipeCdpTransport::new(
                Arc::clone(&self.bus),
                self.session_id.clone(),
            ));
        }
    }

    fn capability_slot(&self) -> Arc<Mutex<CachedSessionCap>> {
        let mut map = lock(session_caps_map());
        map.retain(|_, s| s.try_lock().map(|g| !g.bus.is_closed()).unwrap_or(true));
        if let Some(existing) = map.get(&self.session_id) {
            return Arc::clone(existing);
        }
        if map.len() >= MAX_CACHED_SESSIONS
            && let Some(evict) = map.keys().next().cloned()
        {
            map.remove(&evict);
        }
        let slot = Arc::new(Mutex::new(CachedSessionCap {
            bus: Arc::clone(&self.bus),
            diagnostics: Arc::new(Mutex::new(DiagnosticRings::default())),
            cap: None,
        }));
        map.insert(self.session_id.clone(), Arc::clone(&slot));
        slot
    }
}

#[derive(Clone)]
struct PipeCdpTransport {
    bus: Arc<CdpPipeBus>,
    session_id: String,
    issued: Arc<AtomicBool>,
}

impl PipeCdpTransport {
    fn new(bus: Arc<CdpPipeBus>, session_id: String) -> Self {
        Self {
            bus,
            session_id,
            issued: Arc::new(AtomicBool::new(false)),
        }
    }

    fn send_raw(
        &self,
        sid: Option<&str>,
        method: &str,
        params: Value,
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<String, BrowserFailure> {
        if self.bus.is_closed() {
            return Err(BrowserFailure::Unavailable);
        }
        let val = self
            .bus
            .send_command_within(sid, method, params, timeout)
            .map_err(|_| BrowserFailure::Unavailable)?;
        let out = serde_json::to_string(&val).map_err(|_| BrowserFailure::Unavailable)?;
        (out.len() <= max_bytes)
            .then_some(out)
            .ok_or(BrowserFailure::Capacity)
    }

    fn send_str(
        &self,
        sid: Option<&str>,
        m: &str,
        p: &str,
        max: usize,
        t: Duration,
    ) -> Result<String, BrowserFailure> {
        let v = if p.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(p).map_err(|_| BrowserFailure::InvalidRequest)?
        };
        self.send_raw(sid, m, v, max, t)
    }

    fn cdp_json(&self, method: &str, params: Value) -> Result<Value, BrowserFailure> {
        if self.bus.is_closed() {
            return Err(BrowserFailure::Unavailable);
        }
        self.bus
            .send_command_within(Some(&self.session_id), method, params, STAMP_TIMEOUT)
            .map_err(|_| BrowserFailure::Unavailable)
    }

    fn frame_state(&self) -> Result<(String, String), BrowserFailure> {
        let t = self.cdp_json("Page.getFrameTree", json!({}))?;
        let f = &t["frameTree"]["frame"];
        Ok((
            f["url"].as_str().unwrap_or("").to_owned(),
            f["loaderId"].as_str().unwrap_or("").to_owned(),
        ))
    }
}

impl CdpTransport for PipeCdpTransport {
    fn screenshot_scale(&self, timeout: Duration) -> Result<f64, BrowserFailure> {
        let raw = self.observe(
            "Runtime.evaluate",
            r#"{"expression":"Number(window.devicePixelRatio)||1","returnByValue":true}"#,
            4096,
            timeout,
        )?;
        let val: Value = serde_json::from_str(&raw).map_err(|_| BrowserFailure::Unavailable)?;
        Ok(val
            .pointer("/result/value")
            .and_then(Value::as_f64)
            .filter(|s| s.is_finite() && *s > 0.0)
            .unwrap_or(1.0)
            .clamp(0.5, 4.0))
    }

    fn call(&self, m: &str, p: &str, max: usize, t: Duration) -> Result<String, BrowserFailure> {
        self.issued.store(true, Ordering::Release);
        self.send_str(Some(&self.session_id), m, p, max, t)
    }

    fn observe(&self, m: &str, p: &str, max: usize, t: Duration) -> Result<String, BrowserFailure> {
        self.send_str(Some(&self.session_id), m, p, max, t)
    }

    fn observe_session(
        &self,
        sid: Option<&str>,
        m: &str,
        p: &str,
        max: usize,
        t: Duration,
    ) -> Result<String, BrowserFailure> {
        self.send_str(
            Some(sid.filter(|s| !s.is_empty()).unwrap_or(&self.session_id)),
            m,
            p,
            max,
            t,
        )
    }

    fn stamp(&self) -> Result<DocumentStamp, BrowserFailure> {
        let hist = self.cdp_json("Page.getNavigationHistory", json!({}))?;
        let idx = hist["currentIndex"].as_u64().unwrap_or(0) as usize;
        let nav_id = hist["entries"]
            .as_array()
            .and_then(|a| a.get(idx))
            .and_then(|e| e["id"].as_u64())
            .unwrap_or(1)
            .max(1);
        let (url, loader) = self.frame_state()?;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (loader, url).hash(&mut h);
        Ok(DocumentStamp {
            navigation_id: nav_id,
            generation: h.finish(),
        })
    }

    fn issued(&self) -> bool {
        self.issued.load(Ordering::Acquire)
    }
    fn stopped(&self) -> bool {
        self.bus.is_closed()
    }

    fn settled(&self, before: DocumentStamp) -> Result<Option<TransportSettled>, BrowserFailure> {
        let cur = self.stamp()?;
        if cur == before {
            return Ok(None);
        }
        let ready = self.cdp_json(
            "Runtime.evaluate",
            json!({ "expression": "document.readyState", "returnByValue": true }),
        )?;
        if ready.pointer("/result/value").and_then(Value::as_str) != Some("complete") {
            return Ok(None);
        }
        let (url, _) = self.frame_state()?;
        Ok(Some(TransportSettled {
            url,
            navigation_id: cur.navigation_id,
        }))
    }
}

pub(crate) fn execute_remote_browser_command(
    handle: &RemoteCdpHandle,
    scope: BrowserScope,
    cmd: HostBrowserCommand,
) -> Result<HostBrowserResultData, HostBrowserFailure> {
    let command = host_cmd_to_browser_cmd(cmd)?;
    let slot = handle.capability_slot();
    let mut guard = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !Arc::ptr_eq(&guard.bus, &handle.bus) {
        guard.bus = Arc::clone(&handle.bus);
        guard.diagnostics = Arc::new(Mutex::new(DiagnosticRings::default()));
        guard.cap = None;
    }
    if guard.cap.as_ref().is_none_or(|(s, _)| s != &scope) {
        let port = CdpPort::new(PipeCdpTransport::new(
            Arc::clone(&handle.bus),
            handle.session_id.clone(),
        ));
        guard.cap = Some((
            scope.clone(),
            DevtoolsCapability::with_diagnostics(
                scope.clone(),
                port,
                Arc::clone(&guard.diagnostics),
            ),
        ));
    }
    let (_, cap) = guard.cap.as_mut().expect("initialized above");
    let response = dispatch(cap, BrowserRequest { scope, command }).map_err(map_failure)?;
    let wire =
        serde_json::to_value(response.result).map_err(|_| HostBrowserFailure::Unavailable)?;
    serde_json::from_value(wire).map_err(|_| HostBrowserFailure::Unavailable)
}

impl BrowserPane {
    pub(super) fn bump_nav_seq(&mut self) -> u64 {
        self.page_picker = None;
        self.nav_seq = self.nav_seq.wrapping_add(1);
        self.nav_seq
    }

    pub(super) fn clear_resize_state(&mut self) {
        self.resize_task = None;
        self.resize_trailing_pending = false;
        self.pending_wake_capture = false;
    }

    pub(super) fn live_page(&self) -> Option<(Arc<CdpPipeBus>, String)> {
        self.worker.as_ref()?.live_bus_and_session()
    }

    pub(crate) fn live_cdp_handle(&self) -> Option<RemoteCdpHandle> {
        (!self.mode.is_artifact_sandbox())
            .then(|| self.live_page())
            .flatten()
            .map(|(bus, sid)| RemoteCdpHandle::new(bus, sid))
    }

    pub(crate) fn apply_remote_highlight_clear(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.live_cdp_handle() {
            cx.background_executor()
                .spawn(async move { handle.clear_highlight() })
                .detach();
        }
        cx.notify();
    }

    pub(crate) fn apply_remote_agent_control(&mut self, active: bool, cx: &mut Context<Self>) {
        self.set_agent_controlled(active, cx);
        if !active {
            self.apply_remote_highlight_clear(cx);
        }
    }
}

fn map_failure(f: BrowserFailure) -> HostBrowserFailure {
    use BrowserFailure as BF;
    use HostBrowserFailure as HF;
    match f {
        BF::InvalidRequest => HF::InvalidRequest,
        BF::Capacity => HF::Capacity,
        BF::StaleHandle => HF::StaleHandle,
        BF::Unavailable => HF::Unavailable,
        BF::OutcomeUnknown => HF::OutcomeUnknown,
        BF::Denied => HF::Denied,
        BF::NoAttachment => HF::NoAttachment,
        BF::UserControl => HF::UserControl,
    }
}

fn host_cmd_to_browser_cmd(cmd: HostBrowserCommand) -> Result<BrowserCommand, HostBrowserFailure> {
    use {
        BrowserAction as BA, BrowserCommand as BC, HostBrowserAction as HA,
        HostBrowserCommand as HC, HostWaitCondition as HW, WaitCondition as WC,
    };
    let tok = ElementHandle::from_token;
    Ok(match cmd {
        HC::OpenTab { .. } => return Err(HostBrowserFailure::InvalidRequest),
        HC::Navigate { url } => BC::Navigate { url },
        HC::SnapshotPage {} => BC::SnapshotPage {},
        HC::Act { action } => BC::Act {
            action: match action {
                HA::Click { handle } => BA::Click {
                    handle: tok(handle),
                },
                HA::Fill { handle, value } => BA::Fill {
                    handle: tok(handle),
                    value: FillSecret::new(value.expose().to_owned()),
                },
                HA::Key { handle, key } => BA::Key {
                    handle: tok(handle),
                    key,
                },
                HA::Scroll {
                    handle,
                    delta_x,
                    delta_y,
                } => BA::Scroll {
                    handle: tok(handle),
                    delta_x,
                    delta_y,
                },
            },
        },
        HC::WaitFor {
            condition,
            timeout_ms,
        } => BC::WaitFor {
            condition: match condition {
                HW::Handle { handle } => WC::Handle {
                    handle: tok(handle),
                },
                HW::Text { text } => WC::Text { text },
            },
            timeout_ms,
        },
        HC::Screenshot { region } => BC::Screenshot {
            region: region.map(|r| ViewportRegion {
                x: r.x,
                y: r.y,
                width: r.width,
                height: r.height,
            }),
        },
        HC::ReadConsole { cursor, limit } => BC::ReadConsole { cursor, limit },
        HC::ReadNetwork { cursor, limit } => BC::ReadNetwork { cursor, limit },
        HC::Cdp { method, params } => BC::Cdp { method, params },
    })
}
