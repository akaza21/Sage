//! Shared headless Chromium/Edge process host for multi-tab standard browsing (`B1`, `BP-0`, `W1`, `W3`, `W6`).
//!
//! All standard (non-sandbox) browser tabs share one headless Chromium process over a single
//! anonymous OS pipe (`--remote-debugging-pipe`), with one browser-level `Target.setDiscoverTargets`
//! handler that closes orphan popups centrally and real process-tree RSS accounting via
//! `PipedProcess::member_pids()`. Dropping the last live tab terminates the shared process (`0 MB idle`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, TryLockError, Weak, mpsc};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::cdp_pipe::{CdpError, CdpPipeBus};
use super::chromium_launch::{ClientIdentity, LaunchedTarget, spawn_headless_target};
use super::popup_target::{PopupTargetAction, classify_popup_target};
use super::profile::{prepare_browser_profile, prepare_ephemeral_profile};
pub(super) use super::shared_host_ops::apply_client_identity;
use super::shared_host_ops::{
    PageSessions, WindowSizes, close_target_async, detach_session_async, identity_trace,
};
use sage_core::sync::lock;

const MAX_PENDING_POPUPS_PER_TAB: usize = 4;

type PopupSenderMap = Arc<Mutex<HashMap<String, mpsc::SyncSender<(String, String)>>>>;
type DestroyedFlagMap = Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>;

pub(super) struct SharedBrowserHost {
    bus: Arc<CdpPipeBus>,
    ephemeral_fallback: bool,
    download_host_gen: u64,
    download_staging_dir: PathBuf,
    client_identity: ClientIdentity,
    known_targets: Arc<Mutex<HashSet<String>>>,
    popup_senders: PopupSenderMap,
    destroyed_flags: DestroyedFlagMap,
    creating_count: Arc<AtomicUsize>,
    page_sessions: Arc<Mutex<PageSessions>>,
    windows: WindowSizes,
    target: Mutex<LaunchedTarget>,
}

impl Drop for SharedBrowserHost {
    fn drop(&mut self) {
        super::downloads::cleanup_download_staging(
            self.download_host_gen,
            &self.download_staging_dir,
        );
    }
}

impl SharedBrowserHost {
    pub(super) fn bus(&self) -> Arc<CdpPipeBus> {
        Arc::clone(&self.bus)
    }

    pub(super) fn client_identity(&self) -> &ClientIdentity {
        &self.client_identity
    }

    fn is_alive(&self) -> bool {
        !self.bus.is_closed() && lock(&self.target).process.is_alive()
    }

    fn terminate_and_release_lock(&self) {
        let mut guard = lock(&self.target);
        guard.process.terminate();
        guard.profile_lock = None;
        super::downloads::cleanup_download_staging(
            self.download_host_gen,
            &self.download_staging_dir,
        );
    }

    fn memory_bytes(&self) -> u64 {
        let pids = lock(&self.target).process.member_pids();
        sage_resource_monitor::sum_unique_memory_bytes_for_pids(&pids).0
    }

    fn memory_breakdown(&self) -> sage_resource_monitor::PidMemoryBreakdown {
        let pids = lock(&self.target).process.member_pids();
        sage_resource_monitor::sum_memory_breakdown_for_pids(&pids)
    }

    fn create_page_target(&self) -> Result<(String, String), String> {
        self.creating_count.fetch_add(1, Ordering::AcqRel);
        let res = self.create_page_target_inner();
        self.creating_count.fetch_sub(1, Ordering::AcqRel);
        res
    }

    fn create_page_target_inner(&self) -> Result<(String, String), String> {
        let created = self
            .bus
            .send_command(None, "Target.createTarget", json!({ "url": "about:blank" }))
            .map_err(|e| e.into_message())?;
        let target_id = created["targetId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Chromium Target.createTarget missing targetId".to_owned())?
            .to_owned();
        lock(&self.known_targets).insert(target_id.clone());
        let session_id = self.attach_existing_target_session(&target_id)?;
        Ok((target_id, session_id))
    }

    pub(super) fn register_popup_listener(
        &self,
        opener_target_id: &str,
    ) -> mpsc::Receiver<(String, String)> {
        let (tx, rx) = mpsc::sync_channel(MAX_PENDING_POPUPS_PER_TAB);
        lock(&self.popup_senders).insert(opener_target_id.to_owned(), tx);
        rx
    }

    pub(super) fn register_target_destroyed_flag(&self, target_id: &str) -> Arc<AtomicBool> {
        let flag = Arc::new(AtomicBool::new(false));
        lock(&self.destroyed_flags).insert(target_id.to_owned(), Arc::clone(&flag));
        flag
    }

    pub(super) fn unregister_popup_listener(&self, opener_target_id: &str) {
        lock(&self.popup_senders).remove(opener_target_id);
        lock(&self.destroyed_flags).remove(opener_target_id);
    }

    pub(super) fn ensure_window_covers(
        &self,
        target_id: &str,
        session_id: &str,
        css_w: u32,
        css_h: u32,
    ) {
        self.windows
            .ensure_covers(&self.bus, target_id, session_id, (css_w, css_h));
    }

    pub(super) fn attach_existing_target_session(&self, target_id: &str) -> Result<String, String> {
        let session_id = self.bus.attach_target_id(target_id).inspect_err(|_| {
            self.close_page_target(target_id, None);
        })?;
        apply_client_identity(&self.bus, &session_id, &self.client_identity, None);
        lock(&self.page_sessions).claim(&self.bus, target_id, &session_id);
        Ok(session_id)
    }

    pub(super) fn bring_to_front(&self, session_id: &str, force: bool) {
        lock(&self.page_sessions).bring_to_front(&self.bus, session_id, force);
    }

    pub(super) fn close_page_target(&self, target_id: &str, session_id: Option<&str>) {
        if let Some(sid) = session_id {
            self.bus.unregister_session(sid);
        }
        self.unregister_popup_listener(target_id);
        close_target_async(&self.bus, target_id);
    }

    fn install_browser_target_guard(&self) {
        // P3-1: capture a `Weak<CdpPipeBus>` so the handler stored inside `self.bus` never forms
        // a strong reference cycle that leaks the bus and pipe handle on every host shutdown.
        let bus = Arc::downgrade(&self.bus);
        let identity = self.client_identity.clone();
        let known = Arc::clone(&self.known_targets);
        let senders = Arc::clone(&self.popup_senders);
        let destroyed = Arc::clone(&self.destroyed_flags);
        let creating = Arc::clone(&self.creating_count);
        let pages = Arc::clone(&self.page_sessions);
        self.bus
            .set_browser_event_handler(Box::new(move |msg: Value| {
                if super::downloads_ops::handle_cdp_download_event(&msg) {
                    return;
                }
                let method = msg["method"].as_str().unwrap_or("");
                let ptr_str = |p: &str| msg.pointer(p).and_then(Value::as_str);
                if method == "Target.attachedToTarget" {
                    if let Some(sid) = ptr_str("/params/sessionId")
                        && let Some(bus) = bus.upgrade()
                    {
                        let ttype = ptr_str("/params/targetInfo/type");
                        let waiting = msg
                            .pointer("/params/waitingForDebugger")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let url = ptr_str("/params/targetInfo/url").unwrap_or("");
                        let parent_sid = msg["sessionId"].as_str().unwrap_or("<browser>");
                        identity_trace(format_args!(
                            "Target.attachedToTarget parent_sid={parent_sid} child_sid={sid} type={ttype:?} waiting={waiting} url={url}"
                        ));
                        let tid = ptr_str("/params/targetInfo/targetId").unwrap_or("");
                        let duplicate = ttype == Some("page") && lock(&pages).note_attached(tid, sid);
                        if duplicate {
                            detach_session_async(&bus, sid);
                            return;
                        }
                        apply_client_identity(&bus, sid, &identity, ttype);
                        // W53-P3-5: recurse auto-attach on iframes/workers without `filter` so
                        // nested dedicated workers inherit client identity before running.
                        if matches!(ttype, Some("iframe" | "worker")) {
                            let _ = bus.send_command_async(
                                Some(sid),
                                "Target.setAutoAttach",
                                json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true }),
                            );
                        }
                        if waiting {
                            let _ = bus.send_command_async(
                                Some(sid),
                                "Runtime.runIfWaitingForDebugger",
                                json!({}),
                            );
                        }
                    }
                    return;
                }
                if method == "Target.targetDestroyed"
                    && let Some(tid) = ptr_str("/params/targetId")
                {
                    lock(&known).remove(tid);
                    lock(&pages).forget(tid);
                    lock(&senders).remove(tid);
                    if let Some(flag) = lock(&destroyed).remove(tid) {
                        flag.store(true, Ordering::Release);
                    }
                    if let Some(bus) = bus.upgrade() {
                        bus.wake_session_for_target(tid);
                    }
                    return;
                }
                let mut known_guard = lock(&known);
                let action =
                    classify_popup_target(&msg, &known_guard, creating.load(Ordering::Acquire) > 0);
                let mut wake_opener = None;
                let close_tid = match action {
                    PopupTargetAction::Adopt {
                        opener_id,
                        target_id,
                        url,
                    } => {
                        let delivered = lock(&senders)
                            .get(&opener_id)
                            .is_some_and(|tx| tx.try_send((target_id.clone(), url)).is_ok());
                        if delivered {
                            known_guard.insert(target_id);
                            wake_opener = Some(opener_id);
                            None
                        } else {
                            Some(target_id)
                        }
                    }
                    PopupTargetAction::Close(tid) => Some(tid),
                    PopupTargetAction::Ignore => None,
                };
                drop(known_guard);
                if let Some(opener_id) = wake_opener
                    && let Some(bus) = bus.upgrade()
                {
                    bus.wake_session_for_target(&opener_id);
                }
                if let Some(tid) = close_tid
                    && let Some(bus) = bus.upgrade()
                {
                    close_target_async(&bus, &tid);
                }
            }));
        let _ = self.bus.send_command(
            None,
            "Target.setDiscoverTargets",
            json!({ "discover": true }),
        );
        let filter: Vec<Value> = [
            "page",
            "worker",
            "shared_worker",
            "service_worker",
            "iframe",
        ]
        .into_iter()
        .map(|t| json!({ "type": t, "exclude": false }))
        .collect();
        let _ = self.bus.send_command(
            None,
            "Target.setAutoAttach",
            json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true, "filter": filter }),
        );
    }

    fn close_initial_blank_targets(&self, keep_target_id: &str) {
        let Ok(res) = self.bus.send_command(None, "Target.getTargets", json!({})) else {
            return;
        };
        for info in res["targetInfos"].as_array().into_iter().flatten() {
            if info["type"].as_str() == Some("page")
                && let Some(tid) = info["targetId"].as_str()
                && tid != keep_target_id
            {
                close_target_async(&self.bus, tid);
            }
        }
    }
}

static SHARED_HOST: Mutex<Weak<SharedBrowserHost>> = Mutex::new(Weak::new());
static LAST_PROBE_FAILURE: Mutex<Option<Instant>> = Mutex::new(None);
const PROBE_FAILURE_BACKOFF: Duration = Duration::from_secs(5);

fn live_shared_host() -> Option<Arc<SharedBrowserHost>> {
    SHARED_HOST
        .try_lock()
        .ok()
        .and_then(|g| g.upgrade())
        .filter(|h| h.is_alive())
}

/// Returns `true` when the shared Chromium host process is currently running.
/// Uses `try_lock` so callers never stall behind an in-flight Chromium launch.
pub fn shared_host_is_alive() -> bool {
    live_shared_host().is_some()
}

/// Returns `true` while the shared host runs or a launch holds its slot. A tab dropped mid-launch
/// still publishes a host when its launch completes, which `shared_host_is_alive` cannot see.
pub fn shared_host_is_alive_or_launching() -> bool {
    match SHARED_HOST.try_lock() {
        Ok(slot) => slot.upgrade().is_some_and(|h| h.is_alive()),
        Err(TryLockError::WouldBlock) => true,
        Err(TryLockError::Poisoned(p)) => p.into_inner().upgrade().is_some_and(|h| h.is_alive()),
    }
}

/// Returns non-double-counted memory (bytes) of the shared Chromium process tree (`#1449`),
/// or `0` when the shared host is not running or is currently launching/restarting.
pub fn shared_host_memory_bytes() -> u64 {
    live_shared_host().map_or(0, |h| h.memory_bytes())
}

/// Returns non-double-counted unique memory and summed RSS for the live shared Chromium tree.
pub fn shared_host_memory_breakdown() -> sage_resource_monitor::PidMemoryBreakdown {
    live_shared_host().map_or_else(
        || sage_resource_monitor::sum_memory_breakdown_for_pids(&[]),
        |h| h.memory_breakdown(),
    )
}

/// Runs a short-lived browser-data CDP operation on a temporary target attached to the currently
/// running shared Chromium host (`BP-7`, `P3-9`). Returns `Ok(false)` if no shared host is alive.
pub(super) fn run_on_live_shared_host(
    f: impl FnOnce(&CdpPipeBus, &str) -> Result<(), CdpError>,
) -> Result<bool, String> {
    let Some(host) = lock(&SHARED_HOST).upgrade().filter(|h| h.is_alive()) else {
        return Ok(false);
    };
    let (target_id, session_id) = host.create_page_target()?;
    let done = f(&host.bus, &session_id);
    host.close_page_target(&target_id, Some(&session_id));
    done.map(|()| true).map_err(CdpError::into_message)
}

/// Returns the persistent Chromium profile directory of the currently live shared host, if any.
pub(super) fn live_shared_host_profile_dir() -> Option<PathBuf> {
    let host = lock(&SHARED_HOST).upgrade()?;
    let target = lock(&host.target);
    (!target.ephemeral_profile && !target.profile_dir.as_os_str().is_empty())
        .then(|| target.profile_dir.clone())
}

pub(super) fn acquire_shared_host_tab(
    binary: &Path,
    width: u32,
    height: u32,
    display_scale: f64,
    persistent_profile_dir: Option<&Path>,
) -> Result<(Arc<SharedBrowserHost>, String, String, bool), String> {
    let mut slot = lock(&SHARED_HOST);
    if let Some(host) = slot.upgrade() {
        if host.is_alive() {
            if let Ok((target_id, session_id)) = host.create_page_target() {
                return Ok((host, target_id, session_id, false));
            }
        } else {
            host.terminate_and_release_lock();
        }
    }
    if let Some(failed_at) = *lock(&LAST_PROBE_FAILURE)
        && failed_at.elapsed() < PROBE_FAILURE_BACKOFF
    {
        return Err(
            "Browser engine is recovering after a startup check; retry shortly.".to_owned(),
        );
    }
    let (profile, ephemeral_fallback) = match persistent_profile_dir {
        Some(dir) => prepare_browser_profile(dir).map_err(|e| e.public_message())?,
        None => (prepare_ephemeral_profile()?, false),
    };
    let download_staging_dir = profile.dir.join("downloads-staging");
    let (w, h) = (width.clamp(240, 4096), height.clamp(240, 4096));
    let target =
        spawn_headless_target(binary, w, h, Some(display_scale), None, Some(profile), None)?;
    let bus = Arc::clone(&target.bus);
    let version_info = target.version_info.clone();
    let cache_dir = (!target.ephemeral_profile).then_some(target.profile_dir.as_path());
    // W53-P2-3 / W54-P3-6 / W55-P3-5: fail closed with short backoff before switching staging.
    let client_identity =
        super::chromium_launch::probe_startup_identity(&bus, binary, cache_dir, &version_info)
            .inspect(|_| *lock(&LAST_PROBE_FAILURE) = None)
            .inspect_err(|_| *lock(&LAST_PROBE_FAILURE) = Some(Instant::now()))?;
    let download_host_gen = super::downloads::configure_download_staging(
        download_staging_dir.clone(),
        Some(Arc::downgrade(&bus)),
    );
    if let Err(err) = bus.send_command(
        None,
        "Browser.setDownloadBehavior",
        json!({
            "behavior": "allowAndName",
            "downloadPath": download_staging_dir.to_string_lossy(),
            "eventsEnabled": true,
        }),
    ) {
        tracing::warn!(error = %err.into_message(), "Browser.setDownloadBehavior failed");
    }
    let host = Arc::new(SharedBrowserHost {
        bus: Arc::clone(&bus),
        ephemeral_fallback,
        download_host_gen,
        download_staging_dir,
        client_identity,
        known_targets: Default::default(),
        popup_senders: Default::default(),
        destroyed_flags: Default::default(),
        creating_count: Default::default(),
        page_sessions: Default::default(),
        windows: Default::default(),
        target: Mutex::new(target),
    });
    let (target_id, session_id) = host.create_page_target()?;
    host.close_initial_blank_targets(&target_id);
    host.install_browser_target_guard();
    *slot = Arc::downgrade(&host);
    let warn = host.ephemeral_fallback;
    Ok((host, target_id, session_id, warn))
}
