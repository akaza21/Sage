//! Shared headless Chromium/Edge process host for multi-tab standard browsing (`B1`, `BP-0`, `W1`, `W3`, `W6`).
//!
//! All standard (non-sandbox) browser tabs share one headless Chromium process over a single
//! anonymous OS pipe (`--remote-debugging-pipe`), with one browser-level `Target.setDiscoverTargets`
//! handler that closes orphan popups centrally and real process-tree RSS accounting via
//! `PipedProcess::member_pids()`. Dropping the last live tab terminates the shared process (`0 MB idle`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak, mpsc};

use serde_json::{Value, json};

use super::cdp_pipe::CdpPipeBus;
use super::cdp_wire::lock;
use super::chromium_launch::{LaunchedTarget, spawn_headless_target};
use super::popup_target::{PopupTargetAction, classify_popup_target};
use super::profile::{prepare_browser_profile, prepare_ephemeral_profile};

const MAX_PENDING_POPUPS_PER_TAB: usize = 4;

type PopupSenderMap = Arc<Mutex<HashMap<String, mpsc::SyncSender<(String, String)>>>>;
type DestroyedFlagMap = Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>;

fn apply_client_identity(bus: &CdpPipeBus, sid: &str, identity: &Value) {
    let _ = bus.send_command_async(Some(sid), "Network.setUserAgentOverride", identity.clone());
    let _ = bus.send_command_async(
        Some(sid),
        "Emulation.setUserAgentOverride",
        identity.clone(),
    );
}

fn auto_attach_params(types: &[&str]) -> Value {
    let filter: Vec<Value> = types
        .iter()
        .map(|t| json!({ "type": t, "exclude": false }))
        .collect();
    json!({
        "autoAttach": true,
        "waitForDebuggerOnStart": true,
        "flatten": true,
        "filter": filter,
    })
}

pub(super) struct SharedBrowserHost {
    bus: Arc<CdpPipeBus>,
    ephemeral_fallback: bool,
    download_host_gen: u64,
    download_staging_dir: PathBuf,
    client_identity: Option<Value>,
    known_targets: Arc<Mutex<HashSet<String>>>,
    popup_senders: PopupSenderMap,
    destroyed_flags: DestroyedFlagMap,
    creating_count: Arc<AtomicUsize>,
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
        sage_resource_monitor::sum_rss_bytes_for_pids(&pids)
    }

    fn create_page_target(&self) -> Result<(String, String), String> {
        self.create_target_for_url("about:blank")
    }

    fn create_target_for_url(&self, url: &str) -> Result<(String, String), String> {
        self.creating_count.fetch_add(1, Ordering::AcqRel);
        let res = (|| {
            let created = self
                .bus
                .send_command(None, "Target.createTarget", json!({ "url": url }))
                .map_err(|e| e.into_message())?;
            let target_id = created["targetId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "Chromium Target.createTarget missing targetId".to_owned())?
                .to_owned();
            lock(&self.known_targets).insert(target_id.clone());
            let session_id = self.attach_existing_target_session(&target_id)?;
            Ok((target_id, session_id))
        })();
        self.creating_count.fetch_sub(1, Ordering::AcqRel);
        res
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

    pub(super) fn attach_existing_target_session(&self, target_id: &str) -> Result<String, String> {
        let attached = match self.bus.send_command(
            None,
            "Target.attachToTarget",
            json!({ "targetId": target_id, "flatten": true }),
        ) {
            Ok(v) => v,
            Err(e) => {
                self.close_page_target(target_id, None);
                return Err(e.into_message());
            }
        };
        let session_id = attached["sessionId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                self.close_page_target(target_id, None);
                "Chromium Target.attachToTarget missing sessionId".to_owned()
            })?
            .to_owned();
        self.bus.register_session(session_id.clone());
        if let Some(identity) = &self.client_identity {
            apply_client_identity(&self.bus, &session_id, identity);
        }
        Ok(session_id)
    }

    pub(super) fn close_page_target(&self, target_id: &str, session_id: Option<&str>) {
        if let Some(sid) = session_id {
            self.bus.unregister_session(sid);
        }
        self.unregister_popup_listener(target_id);
        lock(&self.known_targets).remove(target_id);
        if !target_id.is_empty() {
            let _ = self.bus.send_command_async(
                None,
                "Target.closeTarget",
                json!({ "targetId": target_id }),
            );
        }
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
        self.bus
            .set_browser_event_handler(Box::new(move |msg: Value| {
                if super::downloads_ops::handle_cdp_download_event(&msg) {
                    return;
                }
                let method = msg["method"].as_str().unwrap_or("");
                if method == "Target.attachedToTarget" {
                    if let Some(sid) = msg.pointer("/params/sessionId").and_then(Value::as_str)
                        && let Some(bus) = bus.upgrade()
                    {
                        if let Some(id) = identity.as_ref() {
                            apply_client_identity(&bus, sid, id);
                        }
                        if msg
                            .pointer("/params/targetInfo/type")
                            .and_then(Value::as_str)
                            == Some("iframe")
                        {
                            let _ = bus.send_command_async(
                                Some(sid),
                                "Target.setAutoAttach",
                                auto_attach_params(&["iframe", "worker"]),
                            );
                        }
                        if msg
                            .pointer("/params/waitingForDebugger")
                            .and_then(Value::as_bool)
                            .unwrap_or(false)
                        {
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
                    && let Some(tid) = msg.pointer("/params/targetId").and_then(Value::as_str)
                {
                    lock(&known).remove(tid);
                    lock(&senders).remove(tid);
                    if let Some(flag) = lock(&destroyed).remove(tid) {
                        flag.store(true, Ordering::Release);
                    }
                    return;
                }
                let mut known_guard = lock(&known);
                let action =
                    classify_popup_target(&msg, &known_guard, creating.load(Ordering::Acquire) > 0);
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
                            None
                        } else {
                            Some(target_id)
                        }
                    }
                    PopupTargetAction::Close(tid) => Some(tid),
                    PopupTargetAction::Ignore => None,
                };
                drop(known_guard);
                if let Some(tid) = close_tid
                    && let Some(bus) = bus.upgrade()
                {
                    let _ = bus.send_command_async(
                        None,
                        "Target.closeTarget",
                        json!({ "targetId": tid }),
                    );
                }
            }));
        let _ = self.bus.send_command(
            None,
            "Target.setDiscoverTargets",
            json!({ "discover": true }),
        );
        if self.client_identity.is_some() {
            let _ = self.bus.send_command(
                None,
                "Target.setAutoAttach",
                auto_attach_params(&["worker", "shared_worker", "service_worker", "iframe"]),
            );
        }
    }

    fn probe_high_entropy(&self) -> Option<Value> {
        let (tid, sid) = self.create_target_for_url("chrome://version").ok()?;
        let mut hev = None;
        for _ in 0..6 {
            if let Ok(v) = self.bus.send_command(
                Some(&sid),
                "Runtime.evaluate",
                json!({
                    "expression": super::chromium_launch::HIGH_ENTROPY_HINTS_JS,
                    "awaitPromise": true,
                    "returnByValue": true,
                }),
            ) && v["result"]["value"].is_object()
            {
                hev = Some(v["result"]["value"].clone());
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(35));
        }
        self.close_page_target(&tid, Some(&sid));
        hev
    }

    fn close_initial_blank_targets(&self, keep_target_id: &str) {
        let Ok(res) = self.bus.send_command(None, "Target.getTargets", json!({})) else {
            return;
        };
        let Some(infos) = res["targetInfos"].as_array() else {
            return;
        };
        for info in infos {
            if info["type"].as_str() == Some("page")
                && let Some(tid) = info["targetId"].as_str()
                && tid != keep_target_id
            {
                let _ = self.bus.send_command_async(
                    None,
                    "Target.closeTarget",
                    json!({ "targetId": tid }),
                );
            }
        }
    }
}

static SHARED_HOST: OnceLock<Mutex<Weak<SharedBrowserHost>>> = OnceLock::new();

fn shared_host_slot() -> &'static Mutex<Weak<SharedBrowserHost>> {
    SHARED_HOST.get_or_init(|| Mutex::new(Weak::new()))
}

fn live_shared_host() -> Option<Arc<SharedBrowserHost>> {
    shared_host_slot()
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

/// Returns real resident memory (bytes) of the shared Chromium process tree (`W6`/`P2-4`),
/// or `0` when the shared host is not running or is currently launching/restarting.
pub fn shared_host_memory_bytes() -> u64 {
    live_shared_host().map_or(0, |h| h.memory_bytes())
}

/// Runs a short-lived browser-data CDP operation on a temporary target attached to the currently
/// running shared Chromium host (`BP-7`, `P3-9`). Returns `false` if no shared host is alive.
pub(super) fn run_on_live_shared_host(f: impl FnOnce(&CdpPipeBus, &str)) -> bool {
    let Some(host) = lock(shared_host_slot()).upgrade() else {
        return false;
    };
    if !host.is_alive() {
        return false;
    }
    let Ok((target_id, session_id)) = host.create_page_target() else {
        return false;
    };
    f(&host.bus, &session_id);
    host.close_page_target(&target_id, Some(&session_id));
    true
}

pub(super) fn acquire_shared_host_tab(
    binary: &Path,
    width: u32,
    height: u32,
    persistent_profile_dir: Option<&Path>,
) -> Result<(Arc<SharedBrowserHost>, String, String, bool), String> {
    let mut slot = lock(shared_host_slot());
    if let Some(host) = slot.upgrade() {
        if host.is_alive() {
            if let Ok((target_id, session_id)) = host.create_page_target() {
                return Ok((host, target_id, session_id, false));
            }
        } else {
            host.terminate_and_release_lock();
        }
    }
    let (profile, ephemeral_fallback) = match persistent_profile_dir {
        Some(dir) => prepare_browser_profile(dir)?,
        None => (prepare_ephemeral_profile()?, false),
    };
    let download_staging_dir = profile.dir.join("downloads-staging");
    let target = spawn_headless_target(binary, width, height, None, Some(profile))?;
    let bus = Arc::clone(&target.bus);
    let download_host_gen = super::downloads::configure_download_staging(
        download_staging_dir.clone(),
        Some(Arc::downgrade(&bus)),
    );
    let _ = bus.send_command(
        None,
        "Browser.setDownloadBehavior",
        json!({
            "behavior": "allowAndName",
            "downloadPath": download_staging_dir.to_string_lossy(),
            "eventsEnabled": true,
        }),
    );
    let version_info = target.version_info.clone();
    let mut host = SharedBrowserHost {
        bus: Arc::clone(&bus),
        ephemeral_fallback,
        download_host_gen,
        download_staging_dir,
        client_identity: None,
        known_targets: Arc::new(Mutex::new(HashSet::new())),
        popup_senders: Arc::new(Mutex::new(HashMap::new())),
        destroyed_flags: Arc::new(Mutex::new(HashMap::new())),
        creating_count: Arc::new(AtomicUsize::new(0)),
        target: Mutex::new(target),
    };
    let hev = host.probe_high_entropy().unwrap_or(Value::Null);
    host.client_identity =
        super::chromium_launch::build_identity_from_high_entropy(&version_info, &hev);
    let (target_id, session_id) = host.create_page_target()?;
    let host = Arc::new(host);
    host.close_initial_blank_targets(&target_id);
    host.install_browser_target_guard();
    *slot = Arc::downgrade(&host);
    let warn = host.ephemeral_fallback;
    Ok((host, target_id, session_id, warn))
}
