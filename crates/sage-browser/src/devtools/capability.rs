use sage_core::text::clip_utf8;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    BrowserAction, BrowserCapability, BrowserCommand, BrowserFailure, BrowserRequest,
    BrowserResult, BrowserScope, ElementHandle, SnapshotNode, ViewportRegion, WaitCondition,
    validate_request,
};

use super::{
    diagnostics::DiagnosticRings,
    snapshot::{DocumentStamp, NativeNode, project},
};

pub struct PageSnapshot {
    pub stamp: DocumentStamp,
    pub nodes: Vec<NativeNode>,
    pub fallback_text: Option<String>,
    pub embedded_text: String,
}

pub trait DevtoolsPort {
    fn snapshot(&mut self) -> Result<(DocumentStamp, Vec<NativeNode>), BrowserFailure>;
    fn snapshot_page(&mut self) -> Result<PageSnapshot, BrowserFailure> {
        let (stamp, nodes) = self.snapshot()?;
        Ok(PageSnapshot {
            stamp,
            nodes,
            fallback_text: None,
            embedded_text: String::new(),
        })
    }
    fn navigate(&mut self, _url: &str) -> Result<(String, u64), BrowserFailure> {
        Err(BrowserFailure::Unavailable)
    }
    fn act(
        &mut self,
        _stamp: DocumentStamp,
        _backend_id: u64,
        _action: &BrowserAction,
    ) -> Result<bool, BrowserFailure> {
        Err(BrowserFailure::Unavailable)
    }
    fn capture(
        &mut self,
        _region: Option<ViewportRegion>,
    ) -> Result<BrowserResult, BrowserFailure> {
        Err(BrowserFailure::Unavailable)
    }
    fn raw(&mut self, _method: &str, _params: &str) -> Result<String, BrowserFailure> {
        Err(BrowserFailure::Unavailable)
    }
    fn release_developer_objects(&mut self) {}
    fn matches(
        &mut self,
        _condition: &WaitCondition,
        _remaining: Duration,
    ) -> Result<bool, BrowserFailure> {
        Ok(false)
    }
    fn stopped(&self) -> bool {
        false
    }
}

type Handles = HashMap<String, (DocumentStamp, u64)>;

pub struct DevtoolsCapability<P> {
    scope: BrowserScope,
    port: P,
    diagnostics: Arc<Mutex<DiagnosticRings>>,
    cancelled: Arc<AtomicBool>,
    handles: Arc<Mutex<Handles>>,
}

struct SnapshotInvalidation<'a>(&'a Mutex<Handles>);

impl Drop for SnapshotInvalidation<'_> {
    fn drop(&mut self) {
        if let Ok(mut handles) = self.0.lock() {
            handles.clear();
        }
    }
}

impl<P: Clone> Clone for DevtoolsCapability<P> {
    fn clone(&self) -> Self {
        Self {
            scope: self.scope.clone(),
            port: self.port.clone(),
            diagnostics: self.diagnostics.clone(),
            cancelled: self.cancelled.clone(),
            handles: self.handles.clone(),
        }
    }
}

impl<P: DevtoolsPort> DevtoolsCapability<P> {
    #[cfg(any(test, feature = "test-support"))]
    pub fn new(scope: BrowserScope, port: P) -> Self {
        Self::with_diagnostics(scope, port, Arc::default())
    }

    pub fn with_diagnostics(
        scope: BrowserScope,
        port: P,
        diagnostics: Arc<Mutex<DiagnosticRings>>,
    ) -> Self {
        Self {
            scope,
            port,
            diagnostics,
            cancelled: Arc::default(),
            handles: Arc::default(),
        }
    }

    pub fn port_mut(&mut self) -> &mut P {
        &mut self.port
    }

    pub fn release_buffers(&self) -> impl FnOnce() + Send + 'static {
        let (cancelled, handles) = (self.cancelled.clone(), self.handles.clone());
        move || {
            cancelled.store(true, Ordering::SeqCst);
            if let Ok(mut handles) = handles.lock() {
                *handles = HashMap::new();
            }
        }
    }

    #[cfg(any(windows, test))]
    pub fn diagnostic_rings(&self) -> Arc<Mutex<DiagnosticRings>> {
        self.diagnostics.clone()
    }

    #[cfg(windows)]
    pub fn set_diagnostic_rings(&mut self, rings: Arc<Mutex<DiagnosticRings>>) {
        self.diagnostics = rings;
    }

    #[cfg(test)]
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    fn dispatch_mutation<R>(
        &mut self,
        dispatch: impl FnOnce(&mut P) -> Result<R, BrowserFailure>,
    ) -> Result<R, BrowserFailure> {
        let _invalidate = SnapshotInvalidation(&self.handles);
        dispatch(&mut self.port)
    }

    fn wait_for(
        &mut self,
        condition: &WaitCondition,
        timeout_ms: u32,
    ) -> Result<BrowserResult, BrowserFailure> {
        let started = Instant::now();
        let left = || {
            let elapsed = started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;
            timeout_ms.saturating_sub(elapsed)
        };
        let pause = |remaining: u32, limit| Duration::from_millis(remaining.min(limit).into());
        loop {
            if self.cancelled.load(Ordering::SeqCst) {
                return Err(BrowserFailure::Denied);
            }
            let remaining = left();
            if remaining == 0 {
                return Ok(BrowserResult::WaitFor { matched: false });
            }
            if self.port.stopped() {
                return Err(BrowserFailure::Denied);
            }
            if self.port.matches(condition, pause(remaining, 5_000))? {
                return Ok(BrowserResult::WaitFor { matched: true });
            }
            thread::sleep(pause(left(), 100));
        }
    }
}

impl<P: DevtoolsPort> BrowserCapability for DevtoolsCapability<P> {
    fn perform(&mut self, request: &BrowserRequest) -> Result<BrowserResult, BrowserFailure> {
        validate_request(request)?;
        if request.scope != self.scope || self.cancelled.load(Ordering::SeqCst) {
            return Err(BrowserFailure::Denied);
        }
        match &request.command {
            BrowserCommand::OpenTab { .. } => Err(BrowserFailure::InvalidRequest),
            BrowserCommand::Navigate { url } => {
                let (url, navigation_epoch) = self.dispatch_mutation(|port| port.navigate(url))?;
                Ok(BrowserResult::Navigate {
                    url,
                    navigation_epoch,
                })
            }
            BrowserCommand::SnapshotPage {} => {
                let page = self.port.snapshot_page()?;
                let mut handles = held(&self.handles)?;
                if self.cancelled.load(Ordering::SeqCst) {
                    return Err(BrowserFailure::Denied);
                }
                handles.clear();
                let (projected_text, nodes) = project(page.nodes)?;
                let text_cap = sage_core::limits::BROWSER_LIMITS.snapshot_text_bytes;
                let main_text = match page.fallback_text {
                    Some(fallback) => {
                        crate::safe_page_text(&crate::redact_console(&fallback), text_cap, true)
                    }
                    None => projected_text,
                };
                let text = combine_snapshot_text(&main_text, &page.embedded_text, text_cap);
                let nodes = nodes
                    .into_iter()
                    .map(|node| {
                        let token = uuid::Uuid::new_v4().simple().to_string();
                        handles.insert(token.clone(), (page.stamp, node.backend_id));
                        SnapshotNode {
                            handle: ElementHandle::from_token(token),
                            role: node.role,
                            name: node.name,
                        }
                    })
                    .collect();
                Ok(BrowserResult::SnapshotPage {
                    navigation_epoch: page.stamp.navigation_id,
                    text,
                    nodes,
                })
            }
            BrowserCommand::Screenshot { region } => self.port.capture(*region),
            BrowserCommand::ReadConsole { cursor, limit } => {
                let (next_cursor, entries) = held(&self.diagnostics)?.console(*cursor, *limit)?;
                Ok(BrowserResult::ReadConsole {
                    next_cursor,
                    entries,
                })
            }
            BrowserCommand::ReadNetwork { cursor, limit } => {
                let (next_cursor, entries) = held(&self.diagnostics)?.network(*cursor, *limit)?;
                Ok(BrowserResult::ReadNetwork {
                    next_cursor,
                    entries,
                })
            }
            BrowserCommand::Act { action } => {
                let (stamp, backend_id) = held(&self.handles)?
                    .get(action.handle().token())
                    .copied()
                    .ok_or(BrowserFailure::StaleHandle)?;
                let applied = self.dispatch_mutation(|port| port.act(stamp, backend_id, action))?;
                Ok(BrowserResult::Act { applied })
            }
            BrowserCommand::WaitFor {
                condition,
                timeout_ms,
            } => self.wait_for(condition, *timeout_ms),
            BrowserCommand::Cdp { method, params } => {
                let evaluate = method == "Runtime.evaluate";
                let mut params = params.clone();
                if evaluate {
                    params.insert("returnByValue".into(), false.into());
                    params.insert(
                        "objectGroup".into(),
                        crate::developer::DEVELOPER_OBJECT_GROUP.into(),
                    );
                    let limit = crate::developer::EVALUATE_TIMEOUT_MS;
                    let timeout = params
                        .get("timeout")
                        .and_then(serde_json::Value::as_u64)
                        .map_or(limit, |asked| asked.min(limit));
                    params.insert("timeout".into(), timeout.into());
                }
                let params =
                    serde_json::to_string(&params).map_err(|_| BrowserFailure::InvalidRequest)?;
                let result = self.dispatch_mutation(|port| {
                    let result = port.raw(method, &params);
                    if evaluate {
                        port.release_developer_objects();
                    }
                    result
                })?;
                Ok(BrowserResult::Cdp {
                    result: serde_json::from_str(&result)
                        .map_err(|_| BrowserFailure::Unavailable)?,
                })
            }
        }
    }
}

fn held<R>(value: &Mutex<R>) -> Result<MutexGuard<'_, R>, BrowserFailure> {
    value.lock().map_err(|_| BrowserFailure::Unavailable)
}

fn combine_snapshot_text(main: &str, embedded: &str, max_bytes: usize) -> String {
    let separator = |main: &str| match main.is_empty() || embedded.is_empty() {
        true => "",
        false => "\n\n",
    };
    let reserve = (embedded.len() + separator(main).len()).min(max_bytes / 2);
    let mut text = clip_utf8(main, max_bytes - reserve).to_owned();
    let separator = separator(&text);
    let room = max_bytes.saturating_sub(text.len() + separator.len());
    let embedded = clip_utf8(embedded, room);
    if !embedded.is_empty() {
        text.push_str(separator);
        text.push_str(embedded);
    }
    text
}
