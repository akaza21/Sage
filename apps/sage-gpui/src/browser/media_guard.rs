//! Per-frame audio detection & CDP-held mute guard (`W4`/`W5`/`Y3`/`P3-5`) plus per-session CDP
//! event handling (`Page.windowOpen`, OOPIF `Target.attachedToTarget` / `detachedFromTarget`).
//!
//! Unmuted tabs keep page prototypes completely untouched (`P3-5`). When muted, a closure-private
//! lock runs with ZERO symbols or properties placed on `window` (`Y3`), returning a CDP-only
//! `Runtime.RemoteObjectId` so page scripts cannot discover or toggle the mute state via
//! `Object.getOwnPropertySymbols(window)`.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::cdp_pipe::{CdpError, CdpPipeBus};
use super::viewport_hygiene::classify_window_open_event;

const MAX_CHILD_IFRAME_SESSIONS: usize = 32;

const READONLY_AUDIBLE_CHECK_JS: &str = "(() => { \
  const visit = (root) => { \
    if (!root) return false; \
    for (const el of root.querySelectorAll('audio,video')) { \
      if (!el.paused && !el.ended && !el.muted && el.volume > 0) return true; \
    } \
    for (const el of root.querySelectorAll('*')) { \
      if (el.shadowRoot && visit(el.shadowRoot)) return true; \
    } \
    for (const fr of root.querySelectorAll('iframe,frame')) { \
      try { if (fr.contentDocument && visit(fr.contentDocument)) return true; } catch (_) {} \
    } \
    return false; \
  }; \
  return visit(document); \
})()";

/// Closure-private mute lock script with ZERO properties/symbols on `window`.
/// Evaluates to a private `(flag) => bool` controller returned only to CDP as a `RemoteObjectId`.
const MUTE_LOCK_SCRIPT_JS: &str = "(() => { \
  let muted = true; \
  const contexts = new Set(); \
  const mp = typeof HTMLMediaElement !== 'undefined' ? HTMLMediaElement.prototype : null; \
  const md = mp ? Object.getOwnPropertyDescriptor(mp, 'muted') : null; \
  const origGet = md && md.get ? md.get : null; \
  const origSet = md && md.set ? md.set : null; \
  const origPlay = mp && typeof mp.play === 'function' ? mp.play : null; \
  if (mp && origGet && origSet) { \
    try { Object.defineProperty(mp, 'muted', { configurable: false, enumerable: true, \
      get() { return muted ? true : !!origGet.call(this); }, \
      set(v) { origSet.call(this, muted ? true : !!v); } }); } catch (_) {} \
  } \
  if (mp && origPlay) { \
    try { Object.defineProperty(mp, 'play', { configurable: false, writable: false, \
      value: function() { if (muted && origSet) origSet.call(this, true); return origPlay.apply(this, arguments); } }); } catch (_) {} \
  } \
  for (const name of ['AudioContext', 'webkitAudioContext']) { \
    const Orig = window[name]; \
    if (typeof Orig !== 'function') continue; \
    const origResume = Orig.prototype && Orig.prototype.resume; \
    const origSuspend = Orig.prototype && Orig.prototype.suspend; \
    if (Orig.prototype && typeof origResume === 'function') { \
      try { Object.defineProperty(Orig.prototype, 'resume', { configurable: false, writable: false, \
        value: function() { if (muted) return Promise.resolve(); return origResume.apply(this, arguments); } }); } catch (_) {} \
    } \
    const Wrapped = new Proxy(Orig, { construct(t, a, nt) { \
      const c = Reflect.construct(t, a, nt); contexts.add(c); \
      if (muted && typeof origSuspend === 'function') { try { origSuspend.call(c); } catch (_) {} } \
      return c; } }); \
    try { Object.defineProperty(window, name, { value: Wrapped, writable: false, configurable: false }); } catch (_) {} \
  } \
  const applyRoot = (root, flag) => { \
    if (!root) return; \
    for (const el of root.querySelectorAll('audio,video')) { \
      try { if (origSet) origSet.call(el, flag); else el.muted = flag; } catch (_) {} \
    } \
    for (const el of root.querySelectorAll('*')) { \
      if (el.shadowRoot) applyRoot(el.shadowRoot, flag); \
    } \
    for (const fr of root.querySelectorAll('iframe,frame')) { \
      try { if (fr.contentDocument) applyRoot(fr.contentDocument, flag); } catch (_) {} \
    } \
  }; \
  document.addEventListener('play', (e) => { \
    if (muted && e.target && origSet && e.target instanceof HTMLMediaElement) { \
      try { origSet.call(e.target, true); } catch (_) {} \
    } \
  }, true); \
  applyRoot(document, true); \
  return (flag) => { \
    muted = !!flag; \
    applyRoot(document, muted); \
    for (const c of contexts) { \
      try { if (c.state === 'closed') contexts.delete(c); else if (muted) c.suspend(); else c.resume(); } catch (_) {} \
    } \
    return muted; \
  }; \
})()";

pub(super) struct AudioGuard {
    script_ids: HashMap<String, String>,
    remote_controls: HashMap<String, String>,
    child_sessions: Vec<String>,
    pending_new_tab_urls: Vec<String>,
    muted: bool,
}

impl AudioGuard {
    pub(super) fn new() -> Self {
        Self {
            script_ids: HashMap::new(),
            remote_controls: HashMap::new(),
            child_sessions: Vec::new(),
            pending_new_tab_urls: Vec::new(),
            muted: false,
        }
    }

    pub(super) fn cleanup(&mut self, bus: &CdpPipeBus) {
        self.remote_controls.clear();
        self.script_ids.clear();
        for child_sid in self.child_sessions.drain(..) {
            bus.unregister_session(&child_sid);
        }
    }

    fn eval_value(bus: &CdpPipeBus, sid: &str, expression: &str) -> Result<Value, CdpError> {
        let res = bus.send_command(
            Some(sid),
            "Runtime.evaluate",
            json!({ "expression": expression, "returnByValue": true }),
        )?;
        Ok(res["result"]["value"].clone())
    }

    fn apply_mute_on_session(&mut self, bus: &CdpPipeBus, sid: &str) {
        if !self.script_ids.contains_key(sid)
            && let Ok(res) = bus.send_command(
                Some(sid),
                "Page.addScriptToEvaluateOnNewDocument",
                json!({ "source": MUTE_LOCK_SCRIPT_JS }),
            )
            && let Some(id) = res["identifier"].as_str()
        {
            self.script_ids.insert(sid.to_owned(), id.to_owned());
        }
        if let Some(obj_id) = self.remote_controls.get(sid).cloned() {
            let called = bus.send_command(
                Some(sid),
                "Runtime.callFunctionOn",
                json!({
                    "objectId": obj_id,
                    "functionDeclaration": "function(flag) { return this(flag); }",
                    "arguments": [{ "value": true }],
                    "returnByValue": true,
                }),
            );
            if called.is_ok() {
                return;
            }
            self.remote_controls.remove(sid);
        }
        if let Ok(res) = bus.send_command(
            Some(sid),
            "Runtime.evaluate",
            json!({ "expression": MUTE_LOCK_SCRIPT_JS, "returnByValue": false }),
        ) && let Some(obj_id) = res["result"]["objectId"].as_str()
        {
            self.remote_controls
                .insert(sid.to_owned(), obj_id.to_owned());
        }
    }

    fn release_mute_on_session(&mut self, bus: &CdpPipeBus, sid: &str) {
        if let Some(id) = self.script_ids.remove(sid) {
            let _ = bus.send_command_async(
                Some(sid),
                "Page.removeScriptToEvaluateOnNewDocument",
                json!({ "identifier": id }),
            );
        }
        if let Some(obj_id) = self.remote_controls.remove(sid) {
            let _ = bus.send_command(
                Some(sid),
                "Runtime.callFunctionOn",
                json!({
                    "objectId": obj_id,
                    "functionDeclaration": "function(flag) { return this(flag); }",
                    "arguments": [{ "value": false }],
                    "returnByValue": true,
                }),
            );
            let _ = bus.send_command_async(
                Some(sid),
                "Runtime.releaseObject",
                json!({ "objectId": obj_id }),
            );
        }
    }

    pub(super) fn handle_event(&mut self, bus: &CdpPipeBus, is_sandbox: bool, msg: &Value) {
        if is_sandbox {
            return;
        }
        match msg["method"].as_str().unwrap_or("") {
            "Page.windowOpen" => {
                if self.pending_new_tab_urls.len() < 4
                    && let Some(url) = classify_window_open_event(msg)
                {
                    self.pending_new_tab_urls.push(url);
                }
            }
            "Target.attachedToTarget" => {
                let target_type = msg
                    .pointer("/params/targetInfo/type")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if target_type == "iframe"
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
                    self.script_ids.remove(child_sid);
                    self.remote_controls.remove(child_sid);
                    bus.unregister_session(child_sid);
                }
            }
            _ => {}
        }
    }

    pub(super) fn drain_events(&mut self, bus: &CdpPipeBus, session_id: &str, is_sandbox: bool) {
        for msg in bus.drain_session_events(session_id) {
            if msg["method"].as_str() == Some("Page.screencastFrame")
                && let Some(sid) = msg.pointer("/params/sessionId").and_then(Value::as_i64)
            {
                let _ = bus.send_command_async(
                    Some(session_id),
                    "Page.screencastFrameAck",
                    json!({ "sessionId": sid }),
                );
                continue;
            }
            self.handle_event(bus, is_sandbox, &msg);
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
        let children = self.child_sessions.clone();
        if muted {
            self.apply_mute_on_session(bus, session_id);
            for child_sid in &children {
                self.apply_mute_on_session(bus, child_sid);
            }
        } else {
            self.release_mute_on_session(bus, session_id);
            for child_sid in &children {
                self.release_mute_on_session(bus, child_sid);
            }
        }
        Ok(())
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
        if Self::eval_value(bus, session_id, READONLY_AUDIBLE_CHECK_JS)?
            .as_bool()
            .unwrap_or(false)
        {
            return Ok(true);
        }
        for child_sid in self.child_sessions.clone() {
            if Self::eval_value(bus, &child_sid, READONLY_AUDIBLE_CHECK_JS)
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
