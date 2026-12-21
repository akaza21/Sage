//! Main-world JavaScript probes and mute-lock scripts for `AudioGuard`.

const READONLY_MEDIA_CHECK_JS: &str = "(() => { \
  for (const el of document.querySelectorAll('audio,video')) { \
    if (!el.paused && !el.ended && !el.muted && el.volume > 0) return true; \
  } \
  return false; \
})()";

/// Passive lightweight WebAudio tracker (`P3-19`): wraps `AudioContext`/`webkitAudioContext`
/// construction without muting or calling `Runtime.enable`/`Runtime.queryObjects`, answering
/// audible probes over a per-tab unguessable `CustomEvent` channel.
pub(super) fn build_webaudio_probe_script(probe_event: &str) -> String {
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
pub(super) fn build_mute_lock_script(event_name: &str) -> String {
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

pub(super) fn build_channel_toggle_expr(channel_event: &str, flag: bool) -> String {
    format!(
        "(() => {{ const d = {{ mute: {}, handled: false }}; \
         window.dispatchEvent(new CustomEvent('{channel_event}', {{ detail: d }})); \
         return !!d.handled; }})()",
        if flag { "true" } else { "false" },
    )
}

pub(super) fn build_audible_probe_expr(audio_probe_event: &str) -> String {
    format!(
        "(() => {{ \
          if ({READONLY_MEDIA_CHECK_JS}) return true; \
          const d = {{ playing: false }}; \
          window.dispatchEvent(new CustomEvent('{audio_probe_event}', {{ detail: d }})); \
          return !!d.playing; \
        }})()"
    )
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
