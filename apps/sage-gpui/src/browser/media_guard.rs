//! Per-context audio detection & CDP-held mute guard (`W4`/`W5`/`Y3`/`BB4`/`BB16`) plus
//! per-session CDP event handling (`Page.windowOpen`, OOPIF `Target.attachedToTarget`).
//!
//! Unmuted tabs keep page prototypes untouched (`P3-5`). When muted, each default execution
//! context (main frame + same-process iframes + OOPIF child sessions) receives ONE idempotent
//! closure-private lock with ZERO properties/symbols on `window`, held only as a CDP
//! `Runtime.RemoteObjectId` keyed by `(session_id, context_id)`. Pre-existing WebAudio
//! `AudioContext` instances are queried via `Runtime.queryObjects` without prototype patching.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::cdp_pipe::{CdpError, CdpPipeBus};
use super::viewport_hygiene::classify_window_open_event;

const MAX_CHILD_IFRAME_SESSIONS: usize = 32;
const MAX_CONTEXTS_PER_SESSION: usize = 32;

const READONLY_MEDIA_CHECK_JS: &str = "(() => { \
  for (const el of document.querySelectorAll('audio,video')) { \
    if (!el.paused && !el.ended && !el.muted && el.volume > 0) return true; \
  } \
  return false; \
})()";

const AUDIO_PROTO_JS: &str = "typeof AudioContext === 'function' ? AudioContext.prototype : \
  (typeof webkitAudioContext === 'function' ? webkitAudioContext.prototype : null)";
const WEBAUDIO_RUNNING_FN: &str =
    "function() { return this.some(c => c && c.state === 'running'); }";
const WEBAUDIO_SUSPEND_FN: &str = "function() { for (const c of this) { try { if (c && c.state === 'running') c.suspend(); } catch (_) {} } return true; }";
const WEBAUDIO_RESUME_FN: &str = "function() { for (const c of this) { try { if (c && c.state === 'suspended') c.resume(); } catch (_) {} } return true; }";

/// Closure-private mute lock script with ZERO properties/symbols on `window`.
const MUTE_LOCK_SCRIPT_JS: &str = "(() => { \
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
  return (flag) => { \
    muted = !!flag; \
    applyMedia(muted); \
    for (const c of contexts) { \
      try { if (c.state === 'closed') contexts.delete(c); else if (muted) c.suspend(); else c.resume(); } catch (_) {} \
    } \
    return muted; \
  }; \
})()";

pub(super) struct AudioGuard {
    active_contexts: HashMap<String, Vec<i64>>,
    remote_controls: HashMap<(String, i64), String>,
    child_sessions: Vec<String>,
    pending_new_tab_urls: Vec<String>,
    muted: bool,
}

impl AudioGuard {
    pub(super) fn new() -> Self {
        Self {
            active_contexts: HashMap::new(),
            remote_controls: HashMap::new(),
            child_sessions: Vec::new(),
            pending_new_tab_urls: Vec::new(),
            muted: false,
        }
    }

    pub(super) fn cleanup(&mut self, bus: &CdpPipeBus) {
        self.remote_controls.clear();
        self.active_contexts.clear();
        for child_sid in self.child_sessions.drain(..) {
            bus.unregister_session(&child_sid);
        }
    }

    fn contexts_for(&self, sid: &str) -> Vec<i64> {
        self.active_contexts
            .get(sid)
            .filter(|v| !v.is_empty())
            .cloned()
            .unwrap_or_else(|| vec![0])
    }

    fn eval_in_ctx(
        bus: &CdpPipeBus,
        sid: &str,
        ctx_id: Option<i64>,
        expr: &str,
        by_val: bool,
    ) -> Result<Value, CdpError> {
        let mut p = json!({ "expression": expr, "returnByValue": by_val });
        if let Some(id) = ctx_id {
            p["contextId"] = json!(id);
        }
        bus.send_command(Some(sid), "Runtime.evaluate", p)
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

    fn query_webaudio(bus: &CdpPipeBus, sid: &str, ctx_id: Option<i64>, fn_decl: &str) -> bool {
        let Ok(proto) = Self::eval_in_ctx(bus, sid, ctx_id, AUDIO_PROTO_JS, false) else {
            return false;
        };
        let Some(pid) = proto.pointer("/result/objectId").and_then(Value::as_str) else {
            return false;
        };
        let queried = bus.send_command(
            Some(sid),
            "Runtime.queryObjects",
            json!({ "prototypeObjectId": pid }),
        );
        let _ = bus.send_command_async(
            Some(sid),
            "Runtime.releaseObject",
            json!({ "objectId": pid }),
        );
        let Some(aid) = queried.ok().and_then(|v| {
            v.pointer("/objects/objectId")
                .and_then(Value::as_str)
                .map(str::to_owned)
        }) else {
            return false;
        };
        let res = bus.send_command(
            Some(sid),
            "Runtime.callFunctionOn",
            json!({ "objectId": aid, "functionDeclaration": fn_decl, "returnByValue": true }),
        );
        let _ = bus.send_command_async(
            Some(sid),
            "Runtime.releaseObject",
            json!({ "objectId": aid }),
        );
        res.ok()
            .and_then(|v| v.pointer("/result/value").and_then(Value::as_bool))
            .unwrap_or(false)
    }

    fn apply_mute_in_context(&mut self, bus: &CdpPipeBus, sid: &str, ctx_id: i64) {
        let key = (sid.to_owned(), ctx_id);
        let ctx_opt = (ctx_id > 0).then_some(ctx_id);
        let reused = self.remote_controls.get(&key).cloned().is_some_and(|oid| {
            let ok = Self::call_controller(bus, sid, &oid, true).is_ok();
            if !ok {
                self.remote_controls.remove(&key);
            }
            ok
        });
        if !reused
            && let Ok(res) = Self::eval_in_ctx(bus, sid, ctx_opt, MUTE_LOCK_SCRIPT_JS, false)
            && let Some(oid) = res.pointer("/result/objectId").and_then(Value::as_str)
        {
            self.remote_controls.insert(key, oid.to_owned());
        }
        Self::query_webaudio(bus, sid, ctx_opt, WEBAUDIO_SUSPEND_FN);
    }

    fn apply_mute_on_session(&mut self, bus: &CdpPipeBus, sid: &str) {
        for ctx_id in self.contexts_for(sid) {
            self.apply_mute_in_context(bus, sid, ctx_id);
        }
    }

    fn release_mute_on_session(&mut self, bus: &CdpPipeBus, sid: &str) {
        let keys: Vec<_> = self
            .remote_controls
            .keys()
            .filter(|(s, _)| s == sid)
            .cloned()
            .collect();
        for key in keys {
            if let Some(oid) = self.remote_controls.remove(&key) {
                let _ = Self::call_controller(bus, sid, &oid, false);
                let _ = bus.send_command_async(
                    Some(sid),
                    "Runtime.releaseObject",
                    json!({ "objectId": oid }),
                );
            }
        }
        for ctx_id in self.contexts_for(sid) {
            Self::query_webaudio(bus, sid, (ctx_id > 0).then_some(ctx_id), WEBAUDIO_RESUME_FN);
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
            "Runtime.executionContextCreated" => {
                let is_default = msg
                    .pointer("/params/context/auxData/isDefault")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if is_default
                    && !sid.is_empty()
                    && let Some(ctx_id) = msg.pointer("/params/context/id").and_then(Value::as_i64)
                {
                    let list = self.active_contexts.entry(sid.to_owned()).or_default();
                    if !list.contains(&ctx_id) {
                        if list.len() >= MAX_CONTEXTS_PER_SESSION {
                            let old = list.remove(0);
                            self.remote_controls.remove(&(sid.to_owned(), old));
                        }
                        list.push(ctx_id);
                    }
                    if self.muted {
                        self.apply_mute_in_context(bus, sid, ctx_id);
                    }
                }
            }
            "Runtime.executionContextDestroyed" => {
                if !sid.is_empty()
                    && let Some(ctx_id) = msg
                        .pointer("/params/executionContextId")
                        .and_then(Value::as_i64)
                {
                    if let Some(list) = self.active_contexts.get_mut(sid) {
                        list.retain(|&id| id != ctx_id);
                    }
                    self.remote_controls.remove(&(sid.to_owned(), ctx_id));
                }
            }
            "Runtime.executionContextsCleared" if !sid.is_empty() => {
                self.active_contexts.remove(sid);
                self.remote_controls.retain(|(s, _), _| s != sid);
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
                    let _ = bus.send_command_async(Some(&child_sid), "Runtime.enable", json!({}));
                    if self.muted {
                        self.apply_mute_on_session(bus, &child_sid);
                    }
                    self.child_sessions.push(child_sid);
                }
            }
            "Target.detachedFromTarget" => {
                if let Some(child_sid) = msg.pointer("/params/sessionId").and_then(Value::as_str) {
                    self.child_sessions.retain(|s| s != child_sid);
                    self.active_contexts.remove(child_sid);
                    self.remote_controls.retain(|(s, _), _| s != child_sid);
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

    fn is_session_audible(&self, bus: &CdpPipeBus, sid: &str) -> Result<bool, CdpError> {
        for ctx_id in self.contexts_for(sid) {
            let ctx_opt = (ctx_id > 0).then_some(ctx_id);
            let val = Self::eval_in_ctx(bus, sid, ctx_opt, READONLY_MEDIA_CHECK_JS, true)?;
            if val
                .pointer("/result/value")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || Self::query_webaudio(bus, sid, ctx_opt, WEBAUDIO_RUNNING_FN)
            {
                return Ok(true);
            }
        }
        Ok(false)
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
        if self.is_session_audible(bus, session_id)? {
            return Ok(true);
        }
        Ok(self
            .child_sessions
            .clone()
            .iter()
            .any(|s| self.is_session_audible(bus, s).unwrap_or(false)))
    }
}
