//! Lightweight audio detection & persistent CDP-held mute guard (`W4`/`W5`/`P2-3`/`P2-4`) plus
//! per-session CDP event handling (`Page.frameNavigated`, `Page.navigatedWithinDocument`, OOPIF iframes).
//!
//! - Unmuted tabs keep page prototypes untouched and never call `Runtime.enable` or
//!   `Runtime.queryObjects` (`P2-4`).
//! - When muted, each session (main + OOPIF child iframes) installs ONE closure-private lock
//!   with zero `window` properties/symbols, plus `Page.addScriptToEvaluateOnNewDocument` so new
//!   navigations and same-process iframes start locked before any page script executes (`P2-3`).
//! - Unmuting toggles the existing controller to `false` (WITHOUT releasing it) and removes the
//!   new-document script so re-muting on the same document reliably re-engages the original lock.

mod events;
mod scripts;

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use serde_json::{Value, json};

use self::scripts::{
    build_audible_probe_expr, build_channel_toggle_expr, build_mute_lock_script,
    build_webaudio_probe_script,
};
use super::cdp_pipe::{CdpError, CdpPipeBus, PAGE_ANSWER_TIMEOUT};

pub(super) use self::events::{ack_screencast_frame, frame_scroll, scrolled};

const MAX_CHILD_IFRAME_SESSIONS: usize = 32;

#[derive(Default)]
pub(super) struct AudioGuard {
    /// Held CDP `RemoteObjectId` per session; retained across unmute so re-mute toggles the
    /// original closure (`P2-3`). Cleared on top-frame navigation or session detach.
    remote_controls: HashMap<String, String>,
    /// Active `Page.addScriptToEvaluateOnNewDocument` script id per session while muted (`P2-3`).
    doc_script_ids: HashMap<String, String>,
    /// Unguessable per-tab 128-bit `CustomEvent` channel name for toggling the lock (`P2-3`).
    channel_event: String,
    /// Unguessable per-tab 128-bit `CustomEvent` channel for passive WebAudio detection (`P3-19`).
    audio_probe_event: String,
    probe_installed: HashSet<String>,
    child_sessions: Vec<String>,
    muted: bool,
    pub(super) top_frame_id: Option<String>,
    pub(super) top_frame_is_error: bool,
    pub(super) last_top_url: Option<String>,
    pub(super) nav_meta_dirty: bool,
    pub(super) last_nav_same_document: bool,
    pub(super) top_frame_nav_gen: u64,
    pub(super) last_scroll: (f64, f64),
    pub(super) favicon_pending_url: Option<String>,
    pub(super) main_frame_loading: Option<bool>,
    pub(super) pending_screencast: Option<Value>,
    pub(super) stream_behind_since: Option<Instant>,
    pub(super) title_dirty: bool,
}

impl AudioGuard {
    pub(super) fn new() -> Self {
        Self {
            channel_event: format!("sage-m-{}", uuid::Uuid::new_v4().simple()),
            audio_probe_event: format!("sage-a-{}", uuid::Uuid::new_v4().simple()),
            ..Self::default()
        }
    }

    pub(super) fn install_initial_probe(&mut self, bus: &CdpPipeBus, sid: &str) {
        self.ensure_webaudio_probe(bus, sid);
    }

    pub(super) fn cleanup(&mut self, bus: &CdpPipeBus) {
        self.remote_controls.clear();
        self.doc_script_ids.clear();
        self.probe_installed.clear();
        for child_sid in self.child_sessions.drain(..) {
            bus.unregister_session(&child_sid);
        }
    }

    fn ensure_webaudio_probe(&mut self, bus: &CdpPipeBus, sid: &str) {
        if !self.probe_installed.insert(sid.to_owned()) {
            return;
        }
        let source = build_webaudio_probe_script(&self.audio_probe_event);
        let _ = bus.send_command_async(
            Some(sid),
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": source }),
        );
        let _ = bus.send_command_async(
            Some(sid),
            "Runtime.evaluate",
            json!({ "expression": source, "returnByValue": true }),
        );
    }

    fn call_controller(
        bus: &CdpPipeBus,
        sid: &str,
        obj_id: &str,
        flag: bool,
    ) -> Result<Value, CdpError> {
        bus.send_command(
            Some(sid),
            "Runtime.callFunctionOn",
            json!({
                "objectId": obj_id,
                "functionDeclaration": "function(flag) { return this(flag); }",
                "arguments": [{ "value": flag }],
                "returnByValue": true,
            }),
        )
    }

    fn install_new_doc_lock(&mut self, bus: &CdpPipeBus, sid: &str) {
        if self.doc_script_ids.contains_key(sid) {
            return;
        }
        let source = build_mute_lock_script(&self.channel_event);
        if let Ok(res) = bus.send_command(
            Some(sid),
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": source }),
        ) && let Some(id) = res.get("identifier").and_then(Value::as_str)
        {
            self.doc_script_ids.insert(sid.to_owned(), id.to_owned());
        }
    }

    fn dispatch_channel_toggle(&self, bus: &CdpPipeBus, sid: &str, flag: bool) -> bool {
        let expr = build_channel_toggle_expr(&self.channel_event, flag);
        bus.send_command(
            Some(sid),
            "Runtime.evaluate",
            json!({ "expression": expr, "returnByValue": true }),
        )
        .ok()
        .and_then(|v| v.pointer("/result/value").and_then(Value::as_bool))
        .unwrap_or(false)
    }

    fn remove_new_doc_lock(&mut self, bus: &CdpPipeBus, sid: &str) {
        if let Some(id) = self.doc_script_ids.remove(sid) {
            let _ = bus.send_command_async(
                Some(sid),
                "Page.removeScriptToEvaluateOnNewDocument",
                json!({ "identifier": id }),
            );
        }
    }

    fn apply_mute_on_session(&mut self, bus: &CdpPipeBus, sid: &str) {
        self.install_new_doc_lock(bus, sid);
        // P2-1: try the existing controller or channel listener FIRST so documents that loaded
        // while muted (via addScriptToEvaluateOnNewDocument) toggle cleanly without re-evaluating
        // over `configurable: false` descriptors.
        let reused_ctrl = self.remote_controls.get(sid).cloned().is_some_and(|oid| {
            let ok = Self::call_controller(bus, sid, &oid, true).is_ok();
            if !ok {
                self.remote_controls.remove(sid);
            }
            ok
        });
        if reused_ctrl || self.dispatch_channel_toggle(bus, sid, true) {
            return;
        }
        let expr = build_mute_lock_script(&self.channel_event);
        if let Ok(res) = bus.send_command(
            Some(sid),
            "Runtime.evaluate",
            json!({ "expression": expr, "returnByValue": false }),
        ) && let Some(oid) = res.pointer("/result/objectId").and_then(Value::as_str)
        {
            self.remote_controls.insert(sid.to_owned(), oid.to_owned());
        }
    }

    fn release_mute_on_session(&mut self, bus: &CdpPipeBus, sid: &str) {
        self.remove_new_doc_lock(bus, sid);
        let _ = self.dispatch_channel_toggle(bus, sid, false);
        if let Some(oid) = self.remote_controls.get(sid).cloned()
            && Self::call_controller(bus, sid, &oid, false).is_err()
        {
            self.remote_controls.remove(sid);
        }
    }

    pub(super) fn set_muted(
        &mut self,
        bus: &CdpPipeBus,
        session_id: &str,
        is_sandbox: bool,
        muted: bool,
    ) -> Result<(), CdpError> {
        self.muted = muted;
        if is_sandbox {
            return Ok(());
        }
        self.drain_events(bus, session_id, false);
        let mut all = vec![session_id.to_owned()];
        all.extend(self.child_sessions.iter().cloned());
        for sid in all {
            if muted {
                self.apply_mute_on_session(bus, &sid);
            } else {
                self.release_mute_on_session(bus, &sid);
            }
        }
        Ok(())
    }

    fn is_session_audible(
        bus: &CdpPipeBus,
        sid: &str,
        audio_probe_event: &str,
    ) -> Result<bool, CdpError> {
        let expr = build_audible_probe_expr(audio_probe_event);
        let val = bus.send_command_timeout(
            Some(sid),
            "Runtime.evaluate",
            json!({ "expression": expr, "returnByValue": true }),
            PAGE_ANSWER_TIMEOUT,
        )?;
        Ok(val
            .pointer("/result/value")
            .and_then(Value::as_bool)
            .unwrap_or(false))
    }

    pub(super) fn poll_audible(
        &mut self,
        bus: &CdpPipeBus,
        session_id: &str,
        is_sandbox: bool,
    ) -> Result<bool, CdpError> {
        self.drain_events(bus, session_id, is_sandbox);
        if is_sandbox || self.muted {
            return Ok(false);
        }
        self.ensure_webaudio_probe(bus, session_id);
        let probe = self.audio_probe_event.clone();
        if Self::is_session_audible(bus, session_id, &probe)? {
            return Ok(true);
        }
        let children = self.child_sessions.clone();
        for sid in children {
            self.ensure_webaudio_probe(bus, &sid);
            if Self::is_session_audible(bus, &sid, &probe).unwrap_or(false) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
