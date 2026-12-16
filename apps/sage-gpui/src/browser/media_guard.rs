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

use std::collections::HashMap;

use serde_json::{Value, json};

use super::cdp_pipe::{CdpError, CdpPipeBus};

const MAX_CHILD_IFRAME_SESSIONS: usize = 32;

const READONLY_MEDIA_CHECK_JS: &str = "(() => { \
  for (const el of document.querySelectorAll('audio,video')) { \
    if (!el.paused && !el.ended && !el.muted && el.volume > 0) return true; \
  } \
  return false; \
})()";

/// Passive lightweight WebAudio tracker (`P3-19`): wraps `AudioContext`/`webkitAudioContext`
/// construction without muting or calling `Runtime.enable`/`Runtime.queryObjects`, answering
/// audible probes over a per-tab unguessable `CustomEvent` channel.
fn build_webaudio_probe_script(probe_event: &str) -> String {
    format!(
        "(() => {{ \
          const active = new Set(); \
          for (const name of ['AudioContext', 'webkitAudioContext']) {{ \
            const Orig = window[name]; \
            if (typeof Orig !== 'function') continue; \
            const d = Object.getOwnPropertyDescriptor(window, name); \
            if (d && d.configurable === false) continue; \
            const Wrapped = new Proxy(Orig, {{ construct(t, a, nt) {{ \
              const c = Reflect.construct(t, a, nt); active.add(c); return c; \
            }} }}); \
            try {{ Object.defineProperty(window, name, {{ value: Wrapped, writable: true, configurable: true }}); }} catch (_) {{}} \
          }} \
          window.addEventListener('{probe_event}', (e) => {{ \
            for (const c of active) {{ \
              try {{ if (c.state === 'closed') active.delete(c); else if (c.state === 'running') {{ e.detail.playing = true; return; }} }} catch (_) {{}} \
            }} \
          }}, true); \
        }})()"
    )
}

/// Closure-private mute lock template with ZERO properties/symbols on `window`.
/// Listens on a per-session main-world `CustomEvent` channel with an ack flag (`P2-1`) so
/// re-muting on a document that loaded muted toggles the original closure without re-evaluating
/// over `configurable: false` descriptors. Note: main-world DOM/AudioContext patching means a
/// hostile script hooking `EventTarget.prototype.addEventListener` can observe the event name.
fn build_mute_lock_script(event_name: &str) -> String {
    let mut s = String::with_capacity(MUTE_LOCK_SCRIPT_BODY.len() + 200);
    s.push_str(MUTE_LOCK_SCRIPT_BODY);
    s.push_str(&format!(
        " window.addEventListener('{event_name}', (e) => {{ \
            if (e && e.detail && typeof e.detail === 'object') {{ e.detail.handled = true; ctrl(!!e.detail.mute); }} \
            else {{ ctrl(!!e.detail); }} \
          }}, true); return ctrl; }})()"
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
    /// Unguessable per-tab 128-bit `CustomEvent` channel for passive WebAudio detection (`P3-19`).
    audio_probe_event: String,
    probe_installed: HashMap<String, String>,
    child_sessions: Vec<String>,
    muted: bool,
    pub(super) top_frame_id: Option<String>,
    pub(super) top_frame_is_error: bool,
    last_top_url: Option<String>,
    pub(super) nav_meta_dirty: bool,
    pub(super) last_nav_same_document: bool,
    pub(super) favicon_pending_url: Option<String>,
    pub(super) main_frame_loading: Option<bool>,
}

impl AudioGuard {
    pub(super) fn new() -> Self {
        Self {
            remote_controls: HashMap::new(),
            doc_script_ids: HashMap::new(),
            channel_event: format!("sage-m-{}", uuid::Uuid::new_v4().simple()),
            audio_probe_event: format!("sage-a-{}", uuid::Uuid::new_v4().simple()),
            probe_installed: HashMap::new(),
            child_sessions: Vec::new(),
            muted: false,
            top_frame_id: None,
            top_frame_is_error: false,
            last_top_url: None,
            nav_meta_dirty: false,
            last_nav_same_document: false,
            favicon_pending_url: None,
            main_frame_loading: None,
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
        if self.probe_installed.contains_key(sid) {
            return;
        }
        let source = build_webaudio_probe_script(&self.audio_probe_event);
        if let Ok(res) = bus.send_command(
            Some(sid),
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": source }),
        ) && let Some(id) = res.get("identifier").and_then(Value::as_str)
        {
            self.probe_installed.insert(sid.to_owned(), id.to_owned());
        }
        let _ = bus.send_command(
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
        let expr = format!(
            "(() => {{ const d = {{ mute: {}, handled: false }}; \
             window.dispatchEvent(new CustomEvent('{}', {{ detail: d }})); \
             return !!d.handled; }})()",
            if flag { "true" } else { "false" },
            self.channel_event
        );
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

    pub(super) fn handle_event(&mut self, bus: &CdpPipeBus, is_sandbox: bool, msg: &Value) {
        if is_sandbox {
            return;
        }
        let sid = msg["sessionId"].as_str().unwrap_or("");
        match msg["method"].as_str().unwrap_or("") {
            "Page.frameAttached" => {
                if let (Some(fid), Some(top)) = (
                    msg.pointer("/params/frameId").and_then(Value::as_str),
                    self.top_frame_id.as_deref(),
                ) {
                    super::downloads::register_child_frame(fid, top);
                }
            }
            "Page.frameNavigated" => {
                let is_top = msg
                    .pointer("/params/frame/parentId")
                    .and_then(Value::as_str)
                    .is_none();
                if !is_top {
                    if let (Some(fid), Some(top)) = (
                        msg.pointer("/params/frame/id").and_then(Value::as_str),
                        self.top_frame_id.as_deref(),
                    ) {
                        super::downloads::register_child_frame(fid, top);
                    }
                    return;
                }
                if !sid.is_empty() {
                    self.remote_controls.remove(sid);
                    if let Some(fid) = msg
                        .pointer("/params/frame/id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        self.top_frame_id = Some(fid.to_owned());
                    }
                    let unreachable = msg
                        .pointer("/params/frame/unreachableUrl")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.is_empty());
                    let frame_url = msg
                        .pointer("/params/frame/url")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    self.top_frame_is_error =
                        unreachable || frame_url.starts_with("chrome-error://");
                    if !frame_url.is_empty() && frame_url != "about:blank" {
                        self.last_top_url = Some(frame_url.to_owned());
                        self.last_nav_same_document = false;
                        self.nav_meta_dirty = true;
                    }
                }
            }
            "Page.frameStartedLoading" => {
                if let Some(fid) = msg.pointer("/params/frameId").and_then(Value::as_str)
                    && self.top_frame_id.as_deref() == Some(fid)
                {
                    self.main_frame_loading = Some(true);
                }
            }
            "Page.frameStoppedLoading" => {
                if let Some(fid) = msg.pointer("/params/frameId").and_then(Value::as_str)
                    && self.top_frame_id.as_deref() == Some(fid)
                {
                    self.main_frame_loading = Some(false);
                }
            }
            "Page.loadEventFired" => {
                self.main_frame_loading = Some(false);
                if !self.top_frame_is_error
                    && let Some(url) = self.last_top_url.clone()
                {
                    self.favicon_pending_url = Some(url);
                }
            }
            "Page.navigatedWithinDocument" => {
                if let Some(url) = msg
                    .pointer("/params/url")
                    .and_then(Value::as_str)
                    .filter(|u| !u.is_empty())
                {
                    self.last_top_url = Some(url.to_owned());
                    self.last_nav_same_document = true;
                    self.nav_meta_dirty = true;
                    if !self.top_frame_is_error {
                        self.favicon_pending_url = Some(url.to_owned());
                    }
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
                    self.probe_installed.remove(child_sid);
                    bus.unregister_session(child_sid);
                }
            }
            _ => {}
        }
    }

    pub(super) fn drain_events(&mut self, bus: &CdpPipeBus, session_id: &str, is_sandbox: bool) {
        self.drain_events_with(bus, session_id, is_sandbox, |_| {});
    }

    pub(super) fn drain_events_with(
        &mut self,
        bus: &CdpPipeBus,
        session_id: &str,
        is_sandbox: bool,
        mut on_event: impl FnMut(&Value),
    ) {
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
                on_event(&msg);
                self.handle_event(bus, is_sandbox, &msg);
            }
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
        let expr = format!(
            "(() => {{ \
              if ({READONLY_MEDIA_CHECK_JS}) return true; \
              const d = {{ playing: false }}; \
              window.dispatchEvent(new CustomEvent('{audio_probe_event}', {{ detail: d }})); \
              return !!d.playing; \
            }})()"
        );
        let val = bus.send_command(
            Some(sid),
            "Runtime.evaluate",
            json!({ "expression": expr, "returnByValue": true }),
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
