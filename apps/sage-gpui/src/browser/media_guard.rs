//! Lightweight audio detection & persistent CDP-held mute guard (`W4`/`W5`/`P2-3`/`P2-4`) plus
//! per-session CDP event handling (`Page.windowOpen`, `Page.frameNavigated`, OOPIF iframes).
//!
//! - Unmuted tabs keep page prototypes untouched and never call `Runtime.enable` or
//!   `Runtime.queryObjects` (`P2-4`).
//! - When muted, each session (main + OOPIF child iframes) installs ONE closure-private lock
//!   with zero `window` properties/symbols, plus `Page.addScriptToEvaluateOnNewDocument` so new
//!   navigations and same-process iframes start locked before any page script executes (`P2-3`).
//! - Unmuting toggles the existing controller to `false` (WITHOUT releasing it) and removes the
//!   new-document script so re-muting on the same document reliably re-engages the original lock.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::cdp_pipe::{CdpError, CdpPipeBus};
use super::viewport_hygiene::classify_window_open_event;

const MAX_CHILD_IFRAME_SESSIONS: usize = 32;

const READONLY_MEDIA_CHECK_JS: &str = "(() => { \
  for (const el of document.querySelectorAll('audio,video')) { \
    if (!el.paused && !el.ended && !el.muted && el.volume > 0) return true; \
  } \
  return false; \
})()";

/// Closure-private mute lock template with ZERO properties/symbols on `window`.
/// Listens on a per-session unguessable 128-bit UUID `CustomEvent` channel so unmute/re-mute
/// toggles the original closure even when installed by `Page.addScriptToEvaluateOnNewDocument`.
fn build_mute_lock_script(event_name: &str) -> String {
    let mut s = String::with_capacity(MUTE_LOCK_SCRIPT_BODY.len() + 160);
    s.push_str(MUTE_LOCK_SCRIPT_BODY);
    s.push_str(&format!(
        " window.addEventListener('{event_name}', (e) => ctrl(!!e.detail), true); return ctrl; }})()"
    ));
    s
}

const MUTE_LOCK_SCRIPT_BODY: &str = "(() => { \
  let muted = true; \
  const contexts = new Set(); \
  const mp = typeof HTMLMediaElement !== 'undefined' ? HTMLMediaElement.prototype : null; \
  const md = mp ? Object.getOwnPropertyDescriptor(mp, 'muted') : null; \
  const origGet = md && md.get ? md.get : null; \
  const origSet = md && md.set ? md.set : null; \
  const origPlay = mp && typeof mp.play === 'function' ? mp.play : null; \
  if (mp && origGet && origSet && md.configurable !== false) { \
    try { Object.defineProperty(mp, 'muted', { configurable: false, enumerable: true, \
      get() { return muted ? true : !!origGet.call(this); }, \
      set(v) { origSet.call(this, muted ? true : !!v); } }); } catch (_) {} \
  } \
  if (mp && origPlay && Object.getOwnPropertyDescriptor(mp, 'play')?.configurable !== false) { \
    try { Object.defineProperty(mp, 'play', { configurable: false, writable: false, \
      value: function() { if (muted && origSet) origSet.call(this, true); return origPlay.apply(this, arguments); } }); } catch (_) {} \
  } \
  for (const name of ['AudioContext', 'webkitAudioContext']) { \
    const Orig = window[name]; \
    if (typeof Orig !== 'function') continue; \
    const origResume = Orig.prototype && Orig.prototype.resume; \
    const origSuspend = Orig.prototype && Orig.prototype.suspend; \
    if (Orig.prototype && typeof origResume === 'function' \
        && Object.getOwnPropertyDescriptor(Orig.prototype, 'resume')?.configurable !== false) { \
      try { Object.defineProperty(Orig.prototype, 'resume', { configurable: false, writable: false, \
        value: function() { if (muted) return Promise.resolve(); return origResume.apply(this, arguments); } }); } catch (_) {} \
    } \
    if (Object.getOwnPropertyDescriptor(window, name)?.configurable !== false) { \
      const Wrapped = new Proxy(Orig, { construct(t, a, nt) { \
        const c = Reflect.construct(t, a, nt); contexts.add(c); \
        if (muted && typeof origSuspend === 'function') { try { origSuspend.call(c); } catch (_) {} } \
        return c; } }); \
      try { Object.defineProperty(window, name, { value: Wrapped, writable: false, configurable: false }); } catch (_) {} \
    } \
  } \
  const applyMedia = (flag) => { \
    for (const el of document.querySelectorAll('audio,video')) { \
      try { if (origSet) origSet.call(el, flag); else el.muted = flag; } catch (_) {} \
    } \
  }; \
  document.addEventListener('play', (e) => { \
    if (muted && e.target && origSet && e.target instanceof HTMLMediaElement) { \
      try { origSet.call(e.target, true); } catch (_) {} \
    } \
  }, true); \
  applyMedia(true); \
  const ctrl = (flag) => { \
    muted = !!flag; \
    applyMedia(muted); \
    for (const c of contexts) { \
      try { if (c.state === 'closed') contexts.delete(c); else if (muted) c.suspend(); else c.resume(); } catch (_) {} \
    } \
    return muted; \
  };";

pub(super) struct AudioGuard {
    /// Held CDP `RemoteObjectId` per session; retained across unmute so re-mute toggles the
    /// original closure (`P2-3`). Cleared on top-frame navigation or session detach.
    remote_controls: HashMap<String, String>,
    /// Active `Page.addScriptToEvaluateOnNewDocument` script id per session while muted (`P2-3`).
    doc_script_ids: HashMap<String, String>,
    /// Unguessable per-tab 128-bit `CustomEvent` channel name for toggling the lock (`P2-3`).
    channel_event: String,
    child_sessions: Vec<String>,
    pending_new_tab_urls: Vec<String>,
    muted: bool,
}

impl AudioGuard {
    pub(super) fn new() -> Self {
        Self {
            remote_controls: HashMap::new(),
            doc_script_ids: HashMap::new(),
            channel_event: format!("sage-m-{}", uuid::Uuid::new_v4().simple()),
            child_sessions: Vec::new(),
            pending_new_tab_urls: Vec::new(),
            muted: false,
        }
    }

    pub(super) fn cleanup(&mut self, bus: &CdpPipeBus) {
        self.remote_controls.clear();
        self.doc_script_ids.clear();
        for child_sid in self.child_sessions.drain(..) {
            bus.unregister_session(&child_sid);
        }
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

    fn dispatch_channel_toggle(&self, bus: &CdpPipeBus, sid: &str, flag: bool) {
        let expr = format!(
            "window.dispatchEvent(new CustomEvent('{}', {{ detail: {} }}))",
            self.channel_event,
            if flag { "true" } else { "false" }
        );
        let _ = bus.send_command(
            Some(sid),
            "Runtime.evaluate",
            json!({ "expression": expr, "returnByValue": true }),
        );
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
        let reused = self.remote_controls.get(sid).cloned().is_some_and(|oid| {
            let ok = Self::call_controller(bus, sid, &oid, true).is_ok();
            if !ok {
                self.remote_controls.remove(sid);
            }
            ok
        });
        if !reused {
            self.dispatch_channel_toggle(bus, sid, true);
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
    }

    fn release_mute_on_session(&mut self, bus: &CdpPipeBus, sid: &str) {
        self.remove_new_doc_lock(bus, sid);
        self.dispatch_channel_toggle(bus, sid, false);
        if let Some(oid) = self.remote_controls.get(sid).cloned()
            && Self::call_controller(bus, sid, &oid, false).is_err()
        {
            self.remote_controls.remove(sid);
        }
    }

    pub(super) fn handle_event(&mut self, bus: &CdpPipeBus, is_sandbox: bool, msg: &Value) {
        if is_sandbox {
            return;
        }
        let sid = msg["sessionId"].as_str().unwrap_or("");
        match msg["method"].as_str().unwrap_or("") {
            "Page.windowOpen" => {
                if self.pending_new_tab_urls.len() < 4
                    && let Some(url) = classify_window_open_event(msg)
                {
                    self.pending_new_tab_urls.push(url);
                }
            }
            "Page.frameNavigated" => {
                let is_top = msg
                    .pointer("/params/frame/parentId")
                    .and_then(Value::as_str)
                    .is_none();
                if is_top && !sid.is_empty() {
                    self.remote_controls.remove(sid);
                }
            }
            "Target.attachedToTarget" => {
                let is_iframe = msg
                    .pointer("/params/targetInfo/type")
                    .and_then(Value::as_str)
                    == Some("iframe");
                if is_iframe
                    && let Some(child_sid) = msg
                        .pointer("/params/sessionId")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    && !self.child_sessions.iter().any(|s| s == child_sid)
                    && self.child_sessions.len() < MAX_CHILD_IFRAME_SESSIONS
                {
                    let child_sid = child_sid.to_owned();
                    bus.register_session(child_sid.clone());
                    let _ = bus.send_command_async(Some(&child_sid), "Page.enable", json!({}));
                    if self.muted {
                        self.apply_mute_on_session(bus, &child_sid);
                    }
                    self.child_sessions.push(child_sid);
                }
            }
            "Target.detachedFromTarget" => {
                if let Some(child_sid) = msg.pointer("/params/sessionId").and_then(Value::as_str) {
                    self.child_sessions.retain(|s| s != child_sid);
                    self.remote_controls.remove(child_sid);
                    self.doc_script_ids.remove(child_sid);
                    bus.unregister_session(child_sid);
                }
            }
            _ => {}
        }
    }

    pub(super) fn drain_events(&mut self, bus: &CdpPipeBus, session_id: &str, is_sandbox: bool) {
        let mut sessions = Vec::with_capacity(1 + self.child_sessions.len());
        sessions.push(session_id.to_owned());
        sessions.extend(self.child_sessions.iter().cloned());
        for sid in sessions {
            for msg in bus.drain_session_events(&sid) {
                if msg["method"].as_str() == Some("Page.screencastFrame")
                    && let Some(sc_id) = msg.pointer("/params/sessionId").and_then(Value::as_i64)
                {
                    let _ = bus.send_command_async(
                        Some(&sid),
                        "Page.screencastFrameAck",
                        json!({ "sessionId": sc_id }),
                    );
                    continue;
                }
                self.handle_event(bus, is_sandbox, &msg);
            }
        }
    }

    pub(super) fn drain_new_tab_urls(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_new_tab_urls)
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

    fn is_session_audible(bus: &CdpPipeBus, sid: &str) -> Result<bool, CdpError> {
        let val = bus.send_command(
            Some(sid),
            "Runtime.evaluate",
            json!({ "expression": READONLY_MEDIA_CHECK_JS, "returnByValue": true }),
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
        if Self::is_session_audible(bus, session_id)? {
            return Ok(true);
        }
        Ok(self
            .child_sessions
            .iter()
            .any(|sid| Self::is_session_audible(bus, sid).unwrap_or(false)))
    }
}
