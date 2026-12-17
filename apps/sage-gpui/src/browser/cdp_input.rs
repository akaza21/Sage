//! GPUI keyboard input, scroll, and live CDP screencast methods for `ChromiumSession`.

use std::fmt::Write as _;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use gpui::{Image, ImageFormat, KeyDownEvent, RenderImage, SvgRenderer};
use serde_json::{Value, json};

use super::cdp_wire::wipe_string;
use super::chromium::{CdpError, ChromiumSession, FrameSnapshot};
use super::chromium_nav::{decode_capped_jpeg, jpeg_dimensions};
use super::dom_scripts::{
    AutofillOutcome, build_autofill_script, encode_json_string_prealloc, parse_autofill_outcome,
};

#[derive(Clone)]
pub(super) struct LiveFrame {
    pub image: Arc<RenderImage>,
    pub title: String,
    pub url: String,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub draw_width: f32,
    pub draw_height: f32,
    pub is_error_page: bool,
    pub same_document: bool,
    pub scroll_offset: Option<(f64, f64)>,
    pub nav_gen: u64,
}

impl LiveFrame {
    pub(super) fn decode(s: FrameSnapshot, svg: &SvgRenderer) -> Result<Self, String> {
        let image = Image::from_bytes(ImageFormat::Jpeg, s.image_bytes)
            .to_image_data(svg.clone())
            .map_err(|e| format!("Screenshot decode failed: {e}"))?;
        Ok(Self {
            image,
            title: s.title,
            url: s.url,
            can_go_back: s.can_go_back,
            can_go_forward: s.can_go_forward,
            viewport_width: s.viewport_width,
            viewport_height: s.viewport_height,
            draw_width: s.draw_width.max(1.0),
            draw_height: s.draw_height.max(1.0),
            is_error_page: s.is_error_page,
            same_document: s.same_document,
            scroll_offset: s.scroll_offset,
            nav_gen: s.nav_gen,
        })
    }
}

#[derive(Debug, Clone)]
pub(super) struct KeyInputSpec {
    pub key: String,
    pub text: Option<String>,
    pub modifiers: u8,
}

const MAX_SCROLL_DELTA: f64 = 20_000.0;

#[derive(Default)]
pub(super) struct ScrollPending {
    pub seq: u64,
    pub x: f64,
    pub y: f64,
    pub dx: f64,
    pub dy: f64,
}

impl ScrollPending {
    pub(super) fn has_motion(&self) -> bool {
        self.dx.abs() >= 1.0 || self.dy.abs() >= 1.0
    }

    pub(super) fn push(&mut self, nav_seq: u64, x: f64, y: f64, dx: f64, dy: f64) -> bool {
        if ![x, y, dx, dy].into_iter().all(f64::is_finite) || (dx.abs() < 1.0 && dy.abs() < 1.0) {
            return false;
        }
        if self.seq != nav_seq {
            (self.seq, self.dx, self.dy) = (nav_seq, 0.0, 0.0);
        }
        self.dx = (self.dx + dx).clamp(-MAX_SCROLL_DELTA, MAX_SCROLL_DELTA);
        self.dy = (self.dy + dy).clamp(-MAX_SCROLL_DELTA, MAX_SCROLL_DELTA);
        (self.x, self.y) = (x, y);
        true
    }

    pub(super) fn take(&mut self) -> Option<(u64, f64, f64, f64, f64)> {
        self.has_motion().then(|| {
            let out = (self.seq, self.x, self.y, self.dx, self.dy);
            (self.dx, self.dy) = (0.0, 0.0);
            out
        })
    }
}

/// Convert a GPUI `KeyDownEvent` into a CDP key input spec, returning `None` for bare modifiers.
pub(super) fn key_input_from_gpui(ev: &KeyDownEvent) -> Option<KeyInputSpec> {
    let key = ev.keystroke.key.as_str();
    if matches!(
        key,
        "shift" | "control" | "alt" | "platform" | "function" | "capslock"
    ) {
        return None;
    }
    let m = &ev.keystroke.modifiers;
    let modifiers = u8::from(m.alt)
        | (u8::from(m.control) << 1)
        | (u8::from(m.platform) << 2)
        | (u8::from(m.shift) << 3);
    let text = match key {
        _ if m.control || m.alt || m.platform => None,
        "enter" => Some("\r".to_owned()),
        "space" => Some(" ".to_owned()),
        _ => ev
            .keystroke
            .key_char
            .as_deref()
            .filter(|s| !s.is_empty() && !s.chars().all(char::is_control))
            .map(ToOwned::to_owned)
            .or_else(|| {
                let ch = key
                    .chars()
                    .next()
                    .filter(|c| key.len() == c.len_utf8() && !c.is_control())?;
                Some(if m.shift {
                    ch.to_uppercase().to_string()
                } else {
                    ch.to_string()
                })
            }),
    };
    Some(KeyInputSpec {
        key: key.to_owned(),
        text,
        modifiers,
    })
}

const SPECIAL_KEYS: &[(&str, &str, i32)] = &[
    ("enter", "Enter", 13),
    ("backspace", "Backspace", 8),
    ("tab", "Tab", 9),
    ("escape", "Escape", 27),
    ("delete", "Delete", 46),
    ("space", "Space", 32),
    ("left", "ArrowLeft", 37),
    ("up", "ArrowUp", 38),
    ("right", "ArrowRight", 39),
    ("down", "ArrowDown", 40),
    ("home", "Home", 36),
    ("end", "End", 35),
    ("pageup", "PageUp", 33),
    ("pagedown", "PageDown", 34),
];

/// Returns `true` for navigation/control keys that should be dispatched via `KeyDown` rather than IME.
pub(super) fn is_control_nav_key(key: &str) -> bool {
    key != "space" && SPECIAL_KEYS.iter().any(|(k, _, _)| *k == key)
}

/// Map a GPUI key name + optional text to `(cdp_key, cdp_code, windows_virtual_key_code)`.
pub(super) fn cdp_key_mapping<'a>(key: &'a str, text: Option<&'a str>) -> (&'a str, String, i32) {
    if let Some(&(k, code, vk)) = SPECIAL_KEYS.iter().find(|(k, _, _)| *k == key) {
        return (if k == "space" { " " } else { code }, code.to_owned(), vk);
    }
    let display = text.unwrap_or(key);
    let Some(ch) = key.chars().next().filter(|c| key.len() == c.len_utf8()) else {
        return (display, String::new(), 0);
    };
    let u = ch.to_ascii_uppercase();
    match ch {
        c if c.is_ascii_alphabetic() => (display, format!("Key{u}"), u as i32),
        c if c.is_ascii_digit() => (display, format!("Digit{c}"), c as i32),
        _ => (display, String::new(), 0),
    }
}

fn finish_input(
    session: &mut ChromiumSession,
    delay_ms: u64,
    timeout: Duration,
) -> Result<Option<FrameSnapshot>, CdpError> {
    if session.screencast_active && session.sandbox.is_none() {
        session.audio.title_dirty = true;
        return session.poll_screencast_frame(Duration::ZERO);
    }
    thread::sleep(Duration::from_millis(delay_ms));
    session.capture_frame_with_timeout(timeout).map(Some)
}

pub(super) fn dispatch_key(
    session: &mut ChromiumSession,
    spec: &KeyInputSpec,
) -> Result<Option<FrameSnapshot>, CdpError> {
    let (cdp_key, code, vk) = cdp_key_mapping(&spec.key, spec.text.as_deref());
    tracing::debug!(key = %cdp_key, code = %code, vk, mods = spec.modifiers, has_text = spec.text.is_some(), "browser cdp Input.dispatchKeyEvent");
    let key_msg = |kind: &str| {
        json!({
            "type": kind, "key": cdp_key, "code": code,
            "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk, "modifiers": spec.modifiers,
        })
    };
    session.send_cdp("Input.dispatchKeyEvent", key_msg("rawKeyDown"))?;
    if let Some(ref text) = spec.text
        && !text.is_empty()
    {
        let p = json!({ "type": "char", "text": text, "unmodifiedText": text, "modifiers": spec.modifiers });
        session.send_cdp("Input.dispatchKeyEvent", p)?;
    }
    session.send_cdp("Input.dispatchKeyEvent", key_msg("keyUp"))?;
    finish_input(session, 16, super::cdp_pipe::IO_TIMEOUT)
}

pub(super) fn insert_text(
    session: &mut ChromiumSession,
    text: &str,
) -> Result<Option<FrameSnapshot>, CdpError> {
    tracing::debug!(len = text.len(), "browser cdp Input.insertText");
    session.send_cdp("Input.insertText", json!({ "text": text }))?;
    finish_input(session, 16, super::cdp_pipe::IO_TIMEOUT)
}

fn cmd_err(msg: &str) -> CdpError {
    CdpError::Command(msg.to_owned())
}

impl ChromiumSession {
    pub(super) fn scroll_at(
        &mut self,
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
    ) -> Result<Option<FrameSnapshot>, CdpError> {
        if ![x, y, dx, dy].into_iter().all(f64::is_finite) {
            return Err(cmd_err("Invalid scroll event"));
        }
        let cx = x.clamp(0.0, f64::from(self.viewport_width));
        let cy = y.clamp(0.0, f64::from(self.viewport_height));
        let t = super::cdp_pipe::INPUT_TIMEOUT;
        let params = json!({ "type": "mouseWheel", "x": cx, "y": cy, "deltaX": dx, "deltaY": dy });
        self.bus
            .send_command_timeout(
                Some(&self.session_id),
                "Input.dispatchMouseEvent",
                params,
                t,
            )
            .inspect_err(|err| {
                if matches!(err, CdpError::Timeout(_)) {
                    self.restart_screencast_if_active();
                }
            })?;
        // W54: when screencast is active, never block 180 ms per tick or fall back to a slow
        // captureScreenshot; return any already-ready screencast frame immediately and let the
        // 16 ms worker loop paint intermediate + final frames at frame rate.
        if self.screencast_active {
            self.audio.title_dirty = true;
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(30));
        self.capture_frame_with_timeout(t).map(Some)
    }

    pub(super) fn pointer_event(
        &mut self,
        kind: &str,
        x: f64,
        y: f64,
        click_count: u32,
        capture: bool,
    ) -> Result<Option<FrameSnapshot>, CdpError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(cmd_err("Invalid pointer coordinates"));
        }
        let buttons = i32::from(kind != "mouseReleased");
        let params = json!({ "type": kind, "x": x, "y": y, "button": "left", "buttons": buttons, "clickCount": click_count });
        self.send_cdp("Input.dispatchMouseEvent", params)?;
        if !capture {
            return Ok(None);
        }
        finish_input(self, 40, super::cdp_pipe::INPUT_TIMEOUT)
    }

    pub(super) fn build_frame_snapshot(
        &self,
        image_bytes: Vec<u8>,
        scroll_offset: Option<(f64, f64)>,
    ) -> FrameSnapshot {
        // W49-P3-11: `same_document` only applies while the committed top-frame URL still matches
        // the `Page.navigatedWithinDocument` event, so a real navigation frame never inherits `true`.
        let same_document = self.audio.last_nav_same_document
            && self.audio.last_top_url.as_deref() == Some(self.last_url.as_str());
        let draw = |v: u32| (f64::from(v) * self.zoom).round().max(1.0) as f32;
        FrameSnapshot {
            image_bytes,
            title: self.last_title.clone(),
            url: self.last_url.clone(),
            can_go_back: self.last_can_go_back,
            can_go_forward: self.last_can_go_forward,
            viewport_width: self.viewport_width,
            viewport_height: self.viewport_height,
            draw_width: draw(self.viewport_width),
            draw_height: draw(self.viewport_height),
            is_error_page: self.last_is_error_page,
            same_document,
            scroll_offset,
            nav_gen: self.audio.top_frame_nav_gen,
        }
    }

    pub(super) fn poll_screencast_frame(
        &mut self,
        wait: Duration,
    ) -> Result<Option<FrameSnapshot>, CdpError> {
        let deadline = Instant::now() + wait;
        let mut latest = self.audio.pending_screencast.take();
        for _ in 0..16 {
            let rem = latest.as_ref().map_or_else(
                || deadline.saturating_duration_since(Instant::now()),
                |_| Duration::ZERO,
            );
            let Some(msg) = self
                .bus
                .try_recv_session_event(&self.session_id, rem)
                .map_err(CdpError::Transport)?
            else {
                break;
            };
            if msg["method"].as_str() != Some("Page.screencastFrame") {
                self.handle_session_event(&msg);
                if latest.is_none() && Instant::now() >= deadline {
                    break;
                }
                continue;
            }
            super::media_guard::ack_screencast_frame(&self.bus, &self.session_id, &msg)?;
            latest = Some(msg);
        }
        let Some(msg) = latest else { return Ok(None) };
        let scroll = msg.pointer("/params/metadata").and_then(|m| {
            Some((
                m["scrollOffsetX"].as_f64()?.max(0.0),
                m["scrollOffsetY"].as_f64()?.max(0.0),
            ))
        });
        if let Some(s) = scroll {
            let prev = self.audio.last_scroll;
            self.audio.title_dirty |= (s.0 - prev.0).abs() > 0.5 || (s.1 - prev.1).abs() > 0.5;
            self.audio.last_scroll = s;
        }
        let Some(b64) = msg.pointer("/params/data").and_then(Value::as_str) else {
            return Ok(None);
        };
        let Ok(bytes) = decode_capped_jpeg(b64) else {
            return Ok(None);
        };
        // W55-P2-1/P2-2: validate decoded JPEG dimensions against `PhysicalViewport` (single
        // source of truth). Reject transient clip-sized frames (e.g. 480x80) and upgrade zoomed
        // frames whose compositor scale fell below physical target width.
        if let Some((jw, jh)) = jpeg_dimensions(&bytes) {
            if jw < self.viewport_width / 2 || jh < self.viewport_height / 2 {
                return Ok(None);
            }
            let min_w = (f64::from(self.physical_viewport().physical_width) * 0.95) as u32;
            if self.zoom > 1.001 && jw < min_w {
                return self
                    .capture_frame_with_timeout(super::cdp_pipe::INPUT_TIMEOUT)
                    .map(Some);
            }
        }
        Ok(Some(self.build_frame_snapshot(bytes, scroll)))
    }

    pub(super) fn autofill_credentials(
        &mut self,
        expected_origin: &str,
        username: &str,
        password: &sage_browser::PasswordSecret,
    ) -> Result<(AutofillOutcome, Option<FrameSnapshot>), CdpError> {
        if self.sandbox.is_some() {
            return Err(cmd_err("Autofill is disabled in sandboxed preview."));
        }
        let frame_id = self.fetch_top_frame_id()?;
        let world_params = json!({ "frameId": frame_id, "worldName": "sage_autofill" });
        let world = self.send_cdp("Page.createIsolatedWorld", world_params)?;
        let ctx_id = world["executionContextId"]
            .as_i64()
            .ok_or_else(|| cmd_err("Failed to create isolated autofill world."))?;
        let mut expr = build_autofill_script(expected_origin, username, password.expose())
            .map_err(CdpError::Command)?;
        let out = parse_autofill_outcome(&self.eval_in_context_wiped(ctx_id, &mut expr)?);
        if out.origin_mismatch {
            return Err(cmd_err("Page origin changed before autofill; aborted."));
        }
        let snap = match self.capture_frame() {
            Ok(s) => Some(s),
            Err(_) if out.filled_password || out.filled_username => None,
            Err(e) => return Err(e),
        };
        Ok((out, snap))
    }

    fn eval_in_context_wiped(
        &mut self,
        context_id: i64,
        expression: &mut String,
    ) -> Result<Value, CdpError> {
        let id = self.bus.next_id();
        let sid_js = serde_json::to_string(&self.session_id)
            .map_err(|_| cmd_err("Failed to encode CDP session id."))?;
        let encoded = encode_json_string_prealloc(expression.as_str());
        wipe_string(expression);
        let mut expr_js = encoded.map_err(|()| cmd_err("Failed to encode autofill script."))?;
        let mut payload = String::with_capacity(expr_js.len() + sid_js.len() + 144);
        let _ = write!(
            payload,
            r#"{{"id":{id},"sessionId":{sid_js},"method":"Runtime.evaluate","params":{{"contextId":{context_id},"expression":{expr_js},"returnByValue":true}}}}"#
        );
        wipe_string(&mut expr_js);
        let res = self
            .bus
            .send_sensitive_command(id, "Runtime.evaluate", &mut payload)?;
        if res.get("exceptionDetails").is_some() {
            return Err(cmd_err("Autofill script failed in page."));
        }
        Ok(res["result"]["value"].clone())
    }
}
