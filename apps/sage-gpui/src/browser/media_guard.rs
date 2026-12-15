//! Tamper-resistant per-frame audio detection & mute guard (`W4`/`W5`) plus per-session CDP
//! event handling (`Page.windowOpen`, OOPIF `Target.attachedToTarget` / `detachedFromTarget`).

use serde_json::{Value, json};
use uuid::Uuid;

use super::cdp_pipe::{CdpError, CdpPipeBus};
use super::viewport_hygiene::classify_window_open_event;

const MAX_CHILD_IFRAME_SESSIONS: usize = 32;

/// Builds the tamper-resistant per-frame audio detection & mute guard (`W4`/`W5`).
///
/// Runs before page scripts via `Page.addScriptToEvaluateOnNewDocument` in the top frame and
/// every auto-attached iframe session:
/// - tracks all `AudioContext` / `webkitAudioContext` instances in a closure-private `Set`;
/// - locks `HTMLMediaElement.prototype.muted` and `play` while muted so page scripts cannot
///   unmute via `el.muted = false` or `el.play()`;
/// - exposes a non-enumerable control function keyed solely by a per-session random `nonce`.
pub(super) fn build_audio_guard_init_script(nonce: &str, initial_muted: bool) -> String {
    let init_flag = if initial_muted { "true" } else { "false" };
    format!(
        "(() => {{ \
          const sym = Symbol.for('__sage_audio_{nonce}'); \
          if (typeof window[sym] === 'function') {{ window[sym]('setMute', {init_flag}); return; }} \
          let muted = {init_flag}; \
          const contexts = new Set(); \
          const mediaProto = typeof HTMLMediaElement !== 'undefined' ? HTMLMediaElement.prototype : null; \
          const mutedDesc = mediaProto ? Object.getOwnPropertyDescriptor(mediaProto, 'muted') : null; \
          const origGetMuted = mutedDesc && mutedDesc.get ? mutedDesc.get : null; \
          const origSetMuted = mutedDesc && mutedDesc.set ? mutedDesc.set : null; \
          const origPlay = mediaProto && typeof mediaProto.play === 'function' ? mediaProto.play : null; \
          if (mediaProto && origGetMuted && origSetMuted) {{ \
            try {{ \
              Object.defineProperty(mediaProto, 'muted', {{ \
                configurable: false, enumerable: true, \
                get() {{ return muted ? true : !!origGetMuted.call(this); }}, \
                set(v) {{ origSetMuted.call(this, muted ? true : !!v); }} \
              }}); \
            }} catch (_) {{}} \
          }} \
          if (mediaProto && origPlay) {{ \
            try {{ \
              Object.defineProperty(mediaProto, 'play', {{ \
                configurable: false, writable: false, \
                value: function() {{ if (muted && origSetMuted) origSetMuted.call(this, true); return origPlay.apply(this, arguments); }} \
              }}); \
            }} catch (_) {{}} \
          }} \
          const wrapAudioCtx = (name) => {{ \
            const Orig = window[name]; \
            if (typeof Orig !== 'function') return; \
            const origResume = Orig.prototype && Orig.prototype.resume; \
            const origSuspend = Orig.prototype && Orig.prototype.suspend; \
            if (Orig.prototype && typeof origResume === 'function') {{ \
              try {{ \
                Object.defineProperty(Orig.prototype, 'resume', {{ \
                  configurable: false, writable: false, \
                  value: function() {{ if (muted) return Promise.resolve(); return origResume.apply(this, arguments); }} \
                }}); \
              }} catch (_) {{}} \
            }} \
            const Wrapped = new Proxy(Orig, {{ \
              construct(target, args, newTarget) {{ \
                const ctx = Reflect.construct(target, args, newTarget); \
                contexts.add(ctx); \
                if (muted && typeof origSuspend === 'function') {{ try {{ origSuspend.call(ctx); }} catch (_) {{}} }} \
                return ctx; \
              }} \
            }}); \
            try {{ Object.defineProperty(window, name, {{ value: Wrapped, writable: false, configurable: false }}); }} catch (_) {{}} \
          }}; \
          wrapAudioCtx('AudioContext'); \
          wrapAudioCtx('webkitAudioContext'); \
          const applyDoc = (doc, flag) => {{ \
            if (!doc) return; \
            for (const el of doc.querySelectorAll('audio,video')) {{ \
              try {{ if (origSetMuted) origSetMuted.call(el, flag); else el.muted = flag; }} catch (_) {{}} \
            }} \
            for (const fr of doc.querySelectorAll('iframe,frame')) {{ \
              try {{ \
                const cw = fr.contentWindow; \
                if (cw && typeof cw[sym] === 'function') cw[sym]('setMute', flag); \
                else if (fr.contentDocument) applyDoc(fr.contentDocument, flag); \
              }} catch (_) {{}} \
            }} \
          }}; \
          const checkDoc = (doc) => {{ \
            if (!doc) return false; \
            for (const el of doc.querySelectorAll('audio,video')) {{ \
              const m = origGetMuted ? !!origGetMuted.call(el) : !!el.muted; \
              if (!el.paused && !el.ended && !m && el.volume > 0) return true; \
            }} \
            for (const fr of doc.querySelectorAll('iframe,frame')) {{ \
              try {{ \
                const cw = fr.contentWindow; \
                if (cw && typeof cw[sym] === 'function' && cw[sym]('isAudible')) return true; \
                if (fr.contentDocument && checkDoc(fr.contentDocument)) return true; \
              }} catch (_) {{}} \
            }} \
            return false; \
          }}; \
          document.addEventListener('play', (e) => {{ \
            if (muted && e.target && origSetMuted && e.target instanceof HTMLMediaElement) {{ \
              try {{ origSetMuted.call(e.target, true); }} catch (_) {{}} \
            }} \
          }}, true); \
          const ctl = (cmd, arg) => {{ \
            if (cmd === 'setMute') {{ \
              muted = !!arg; \
              applyDoc(document, muted); \
              for (const ctx of contexts) {{ \
                try {{ \
                  if (ctx.state === 'closed') {{ contexts.delete(ctx); continue; }} \
                  if (muted) ctx.suspend(); else ctx.resume(); \
                }} catch (_) {{}} \
              }} \
              return muted; \
            }} \
            if (cmd === 'isAudible') {{ \
              if (muted) return false; \
              if (checkDoc(document)) return true; \
              for (const ctx of contexts) {{ \
                if (ctx.state === 'closed') {{ contexts.delete(ctx); continue; }} \
                if (ctx.state === 'running') return true; \
              }} \
              return false; \
            }} \
            return false; \
          }}; \
          try {{ \
            Object.defineProperty(window, sym, {{ value: ctl, enumerable: false, writable: false, configurable: false }}); \
          }} catch (_) {{}} \
        }})()"
    )
}

pub(super) fn build_audio_guard_call(nonce: &str, cmd: &str, arg: Option<bool>) -> String {
    match arg {
        Some(v) => format!(
            "(() => {{ const f = window[Symbol.for('__sage_audio_{nonce}')]; return typeof f === 'function' ? f('{cmd}', {}) : false; }})()",
            if v { "true" } else { "false" }
        ),
        None => format!(
            "(() => {{ const f = window[Symbol.for('__sage_audio_{nonce}')]; return typeof f === 'function' ? f('{cmd}') : false; }})()"
        ),
    }
}

pub(super) struct AudioGuard {
    nonce: String,
    script_id: Option<String>,
    child_sessions: Vec<String>,
    pending_new_tab_urls: Vec<String>,
    muted: bool,
}

impl AudioGuard {
    pub(super) fn new() -> Self {
        Self {
            nonce: Uuid::new_v4().simple().to_string(),
            script_id: None,
            child_sessions: Vec::new(),
            pending_new_tab_urls: Vec::new(),
            muted: false,
        }
    }

    pub(super) fn cleanup(&mut self, bus: &CdpPipeBus) {
        for child_sid in self.child_sessions.drain(..) {
            bus.unregister_session(&child_sid);
        }
    }

    fn eval_on(bus: &CdpPipeBus, sid: &str, expression: &str) -> Result<Value, CdpError> {
        let res = bus.send_command(
            Some(sid),
            "Runtime.evaluate",
            json!({ "expression": expression, "returnByValue": true }),
        )?;
        Ok(res["result"]["value"].clone())
    }

    pub(super) fn install(
        &mut self,
        bus: &CdpPipeBus,
        session_id: &str,
        muted: bool,
    ) -> Result<(), CdpError> {
        if let Some(old_id) = self.script_id.take() {
            let _ = bus.send_command(
                Some(session_id),
                "Page.removeScriptToEvaluateOnNewDocument",
                json!({ "identifier": old_id }),
            );
        }
        let source = build_audio_guard_init_script(&self.nonce, muted);
        let res = bus.send_command(
            Some(session_id),
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": source }),
        )?;
        self.script_id = res["identifier"].as_str().map(str::to_owned);
        let _ = Self::eval_on(bus, session_id, &source);
        Ok(())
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
                    let init_src = build_audio_guard_init_script(&self.nonce, self.muted);
                    let _ = bus.send_command_async(
                        Some(&child_sid),
                        "Page.addScriptToEvaluateOnNewDocument",
                        json!({ "source": init_src }),
                    );
                    let _ = Self::eval_on(bus, &child_sid, &init_src);
                    if self.muted {
                        let call = build_audio_guard_call(&self.nonce, "setMute", Some(true));
                        let _ = Self::eval_on(bus, &child_sid, &call);
                    }
                    self.child_sessions.push(child_sid);
                }
            }
            "Target.detachedFromTarget" => {
                if let Some(child_sid) = msg.pointer("/params/sessionId").and_then(Value::as_str) {
                    self.child_sessions.retain(|s| s != child_sid);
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
        let _ = self.install(bus, session_id, muted);
        let call = build_audio_guard_call(&self.nonce, "setMute", Some(muted));
        let _ = Self::eval_on(bus, session_id, &call);
        for child_sid in self.child_sessions.clone() {
            let _ = Self::eval_on(bus, &child_sid, &call);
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
        let call = build_audio_guard_call(&self.nonce, "isAudible", None);
        if Self::eval_on(bus, session_id, &call)?
            .as_bool()
            .unwrap_or(false)
        {
            return Ok(true);
        }
        for child_sid in self.child_sessions.clone() {
            if Self::eval_on(bus, &child_sid, &call)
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
