//! Shared headless Chromium/Edge process host for multi-tab standard browsing (`B1`, `BP-0`, `W1`, `W3`, `W6`).
//!
//! All standard (non-sandbox) browser tabs share one headless Chromium process over a single
//! anonymous OS pipe (`--remote-debugging-pipe`), with one browser-level `Target.setDiscoverTargets`
//! handler that closes orphan popups centrally and real process-tree RSS accounting via
//! `PipedProcess::member_pids()`. Dropping the last live tab terminates the shared process (`0 MB idle`).

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use serde_json::{Value, json};

use super::cdp_pipe::CdpPipeBus;
use super::chromium_launch::{LaunchedTarget, spawn_headless_target};
use super::profile::{prepare_browser_profile, prepare_ephemeral_profile};

pub(super) struct SharedBrowserHost {
    bus: Arc<CdpPipeBus>,
    ephemeral_fallback: bool,
    known_targets: Arc<Mutex<HashSet<String>>>,
    creating_count: Arc<AtomicUsize>,
    target: Mutex<LaunchedTarget>,
}

impl SharedBrowserHost {
    fn is_alive(&self) -> bool {
        if self.bus.is_closed() {
            return false;
        }
        let mut guard = self
            .target
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.process.is_alive()
    }

    fn terminate_and_release_lock(&self) {
        let mut guard = self
            .target
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.process.terminate();
        guard.release_profile_lock();
    }

    fn memory_bytes(&self) -> u64 {
        let pids = {
            let guard = self
                .target
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.process.member_pids()
        };
        sage_resource_monitor::sum_rss_bytes_for_pids(&pids)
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
        self.known_targets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(target_id.clone());
        let attached = match self.bus.send_command(
            None,
            "Target.attachToTarget",
            json!({ "targetId": target_id, "flatten": true }),
        ) {
            Ok(v) => v,
            Err(e) => {
                self.close_page_target(&target_id, None);
                return Err(e.into_message());
            }
        };
        let session_id = attached["sessionId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                self.close_page_target(&target_id, None);
                "Chromium Target.attachToTarget missing sessionId".to_owned()
            })?
            .to_owned();
        self.bus.register_session(session_id.clone());
        Ok((target_id, session_id))
    }

    fn close_page_target(&self, target_id: &str, session_id: Option<&str>) {
        if let Some(sid) = session_id {
            self.bus.unregister_session(sid);
        }
        self.known_targets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(target_id);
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
        let known = Arc::clone(&self.known_targets);
        let creating = Arc::clone(&self.creating_count);
        self.bus
            .set_browser_event_handler(Box::new(move |msg: Value| {
                let method = msg["method"].as_str().unwrap_or("");
                if method == "Target.targetDestroyed"
                    && let Some(tid) = msg.pointer("/params/targetId").and_then(Value::as_str)
                {
                    known
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .remove(tid);
                    return;
                }
                let known_guard = known
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let tid = should_close_popup_target(
                    &msg,
                    &known_guard,
                    creating.load(Ordering::Acquire) > 0,
                );
                drop(known_guard);
                if let Some(tid) = tid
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

/// Pure popup-target guard called by the shared host's browser-level `Target.setDiscoverTargets`
/// listener (`Y9`/`P3-11`): closes unknown page targets opened by an opener or orphan `noopener`
/// targets (including those that start at `about:blank` and navigate on `Target.targetInfoChanged`).
pub fn should_close_popup_target(
    msg: &Value,
    known_targets: &HashSet<String>,
    creating_tab: bool,
) -> Option<String> {
    let method = msg["method"].as_str().unwrap_or("");
    if !matches!(method, "Target.targetCreated" | "Target.targetInfoChanged") {
        return None;
    }
    let info = msg.pointer("/params/targetInfo")?;
    if info["type"].as_str() != Some("page") {
        return None;
    }
    let tid = info["targetId"].as_str().filter(|s| !s.is_empty())?;
    if known_targets.contains(tid) {
        return None;
    }
    let has_opener = info["openerId"].as_str().is_some_and(|s| !s.is_empty());
    let url = info["url"].as_str().unwrap_or("");
    let is_orphan_noopener =
        !has_opener && !creating_tab && !url.is_empty() && url != "about:blank";
    (has_opener || is_orphan_noopener).then(|| tid.to_owned())
}

static SHARED_HOST: OnceLock<Mutex<Weak<SharedBrowserHost>>> = OnceLock::new();

fn shared_host_slot() -> &'static Mutex<Weak<SharedBrowserHost>> {
    SHARED_HOST.get_or_init(|| Mutex::new(Weak::new()))
}

/// Returns `true` when the shared Chromium host process is currently running.
/// Uses `try_lock` so callers never stall behind an in-flight Chromium launch.
pub fn shared_host_is_alive() -> bool {
    shared_host_slot()
        .try_lock()
        .ok()
        .and_then(|g| g.upgrade())
        .is_some_and(|h| h.is_alive())
}

/// Returns real resident memory (bytes) of the shared Chromium process tree (`W6`/`P2-4`),
/// or `0` when the shared host is not running or is currently launching/restarting.
pub fn shared_host_memory_bytes() -> u64 {
    let Some(host) = shared_host_slot().try_lock().ok().and_then(|g| g.upgrade()) else {
        return 0;
    };
    if !host.is_alive() {
        return 0;
    }
    host.memory_bytes()
}

/// Runs a short-lived browser-data CDP operation on a temporary target attached to the currently
/// running shared Chromium host (`BP-7`). Returns `false` if no shared host is alive.
pub(super) fn run_on_live_shared_host(f: impl FnOnce(&CdpPipeBus, &str)) -> bool {
    let Some(host) = shared_host_slot().try_lock().ok().and_then(|g| g.upgrade()) else {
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

pub(super) enum BrowserTargetHandle {
    Isolated {
        target: LaunchedTarget,
        session_id: String,
    },
    SharedTab {
        host: Arc<SharedBrowserHost>,
        target_id: String,
        session_id: String,
    },
}

impl BrowserTargetHandle {
    pub(super) fn bus(&self) -> Arc<CdpPipeBus> {
        match self {
            Self::Isolated { target, .. } => Arc::clone(&target.bus),
            Self::SharedTab { host, .. } => Arc::clone(&host.bus),
        }
    }

    pub(super) fn session_id(&self) -> &str {
        match self {
            Self::Isolated { session_id, .. } | Self::SharedTab { session_id, .. } => session_id,
        }
    }
}

impl Drop for BrowserTargetHandle {
    fn drop(&mut self) {
        match self {
            Self::Isolated { target, session_id } => {
                target.bus.unregister_session(session_id);
            }
            Self::SharedTab {
                host,
                target_id,
                session_id,
            } => {
                host.close_page_target(target_id, Some(session_id));
            }
        }
    }
}

fn attach_isolated_page(target: &LaunchedTarget) -> Result<String, String> {
    let res = target
        .bus
        .send_command(None, "Target.getTargets", json!({}))
        .map_err(|e| e.into_message())?;
    let existing = res["targetInfos"].as_array().and_then(|infos| {
        infos
            .iter()
            .find(|t| t["type"].as_str() == Some("page"))
            .and_then(|t| t["targetId"].as_str())
            .map(str::to_owned)
    });
    let target_id = match existing {
        Some(id) => id,
        None => {
            let created = target
                .bus
                .send_command(None, "Target.createTarget", json!({ "url": "about:blank" }))
                .map_err(|e| e.into_message())?;
            created["targetId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "Sandbox Chromium missing page targetId".to_owned())?
                .to_owned()
        }
    };
    let attached = target
        .bus
        .send_command(
            None,
            "Target.attachToTarget",
            json!({ "targetId": target_id, "flatten": true }),
        )
        .map_err(|e| e.into_message())?;
    let session_id = attached["sessionId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Sandbox Chromium attachToTarget missing sessionId".to_owned())?
        .to_owned();
    target.bus.register_session(session_id.clone());
    Ok(session_id)
}

/// Acquires a CDP page target over `--remote-debugging-pipe`: isolated ephemeral process for
/// HTML artifact sandboxes, or a fresh independent page target on the single shared Chromium
/// persistent profile for standard tabs. Returns `(handle, ephemeral_fallback_warning)`.
pub(super) fn acquire_browser_target(
    binary: &Path,
    width: u32,
    height: u32,
    artifact_sandbox_allowed_url: Option<&str>,
    persistent_profile_dir: Option<&Path>,
) -> Result<(BrowserTargetHandle, bool), String> {
    if artifact_sandbox_allowed_url.is_some() {
        let target =
            spawn_headless_target(binary, width, height, artifact_sandbox_allowed_url, None)?;
        let session_id = attach_isolated_page(&target)?;
        return Ok((BrowserTargetHandle::Isolated { target, session_id }, false));
    }
    let mut slot = shared_host_slot()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(host) = slot.upgrade() {
        if host.is_alive() {
            if let Ok((target_id, session_id)) = host.create_page_target() {
                return Ok((
                    BrowserTargetHandle::SharedTab {
                        host,
                        target_id,
                        session_id,
                    },
                    false,
                ));
            }
        } else {
            // Y7 (P2-6): terminate the old Chromium tree BEFORE releasing the profile lock so a
            // dead bus with a still-living browser never collides on `--user-data-dir`.
            host.terminate_and_release_lock();
        }
    }
    let (profile, ephemeral_fallback) = match persistent_profile_dir {
        Some(dir) => prepare_browser_profile(dir)?,
        None => (prepare_ephemeral_profile()?, false),
    };
    let target = spawn_headless_target(binary, width, height, None, Some(profile))?;
    let bus = Arc::clone(&target.bus);
    let host = Arc::new(SharedBrowserHost {
        bus,
        ephemeral_fallback,
        known_targets: Arc::new(Mutex::new(HashSet::new())),
        creating_count: Arc::new(AtomicUsize::new(0)),
        target: Mutex::new(target),
    });
    let (target_id, session_id) = host.create_page_target()?;
    host.close_initial_blank_targets(&target_id);
    host.install_browser_target_guard();
    *slot = Arc::downgrade(&host);
    let warn = host.ephemeral_fallback;
    Ok((
        BrowserTargetHandle::SharedTab {
            host,
            target_id,
            session_id,
        },
        warn,
    ))
}
