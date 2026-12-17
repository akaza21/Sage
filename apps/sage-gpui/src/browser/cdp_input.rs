//! GPUI keyboard input, scroll, and live CDP screencast methods for `ChromiumSession`.

use std::fmt::Write as _;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use gpui::{Image, ImageFormat, KeyDownEvent, RenderImage, SvgRenderer};
use serde_json::{Value, json};

use super::cdp_wire::wipe_string;
use super::chromium::{CdpError, ChromiumSession, FrameSnapshot};
use super::chromium_nav::decode_capped_jpeg;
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
        if !x.is_finite()
            || !y.is_finite()
            || !dx.is_finite()
            || !dy.is_finite()
            || (dx.abs() < 1.0 && dy.abs() < 1.0)
        {
            return false;
        }
        if self.seq != nav_seq {
            (self.seq, self.dx, self.dy) = (nav_seq, 0.0, 0.0);
        }
        self.dx = (self.dx + dx).clamp(-MAX_SCROLL_DELTA, MAX_SCROLL_DELTA);
        self.dy = (self.dy + dy).clamp(-MAX_SCROLL_DELTA, MAX_SCROLL_DELTA);
        self.x = x;
        self.y = y;
        true
    }

    pub(super) fn take(&mut self) -> Option<(u64, f64, f64, f64, f64)> {
        self.has_motion().then(|| {
            let out = (self.seq, self.x, self.y, self.dx, self.dy);
            self.dx = 0.0;
            self.dy = 0.0;
            out
        })
    }
}

/// Convert a GPUI `KeyDownEvent` into a CDP key input spec, returning `None` for bare modifiers.
pub(super) fn key_input_from_gpui(ev: &KeyDownEvent) -> Option<KeyInputSpec> {
    let ks = &ev.keystroke;
    let key = ks.key.as_str();
    if matches!(
        key,
        "shift" | "control" | "alt" | "platform" | "function" | "capslock"
    ) {
        return None;
    }
    let m = &ks.modifiers;
    let modifiers = u8::from(m.alt)
        | (u8::from(m.control) << 1)
        | (u8::from(m.platform) << 2)
        | (u8::from(m.shift) << 3);
    let has_shortcut_mod = m.control || m.alt || m.platform;
    let text = if has_shortcut_mod {
        None
    } else if key == "enter" {
        Some("\r".to_owned())
    } else if key == "space" {
        Some(" ".to_owned())
    } else {
        ks.key_char
            .as_deref()
            .filter(|s| !s.is_empty() && !s.chars().all(|c| c.is_control()))
            .map(ToOwned::to_owned)
            .or_else(|| {
                let mut chars = key.chars();
                let ch = chars.next()?;
                (chars.next().is_none() && !ch.is_control()).then(|| {
                    if m.shift {
                        ch.to_uppercase().to_string()
                    } else {
                        ch.to_string()
                    }
                })
            })
    };
    Some(KeyInputSpec {
        key: key.to_owned(),
        text,
        modifiers,
    })
}

/// Map a GPUI key name + optional text to `(cdp_key, cdp_code, windows_virtual_key_code)`.
pub(super) fn cdp_key_mapping<'a>(key: &'a str, text: Option<&'a str>) -> (&'a str, String, i32) {
    match key {
        "enter" => ("Enter", "Enter".to_owned(), 13),
        "backspace" => ("Backspace", "Backspace".to_owned(), 8),
        "tab" => ("Tab", "Tab".to_owned(), 9),
        "escape" => ("Escape", "Escape".to_owned(), 27),
        "delete" => ("Delete", "Delete".to_owned(), 46),
        "space" => (" ", "Space".to_owned(), 32),
        "left" => ("ArrowLeft", "ArrowLeft".to_owned(), 37),
        "up" => ("ArrowUp", "ArrowUp".to_owned(), 38),
        "right" => ("ArrowRight", "ArrowRight".to_owned(), 39),
        "down" => ("ArrowDown", "ArrowDown".to_owned(), 40),
        "home" => ("Home", "Home".to_owned(), 36),
        "end" => ("End", "End".to_owned(), 35),
        "pageup" => ("PageUp", "PageUp".to_owned(), 33),
        "pagedown" => ("PageDown", "PageDown".to_owned(), 34),
        _ => {
            let display = text.unwrap_or(key);
            let mut chars = key.chars();
            if let (Some(ch), None) = (chars.next(), chars.next()) {
                let upper = ch.to_ascii_uppercase();
                let (code, vk) = if upper.is_ascii_alphabetic() {
                    (format!("Key{upper}"), upper as i32)
                } else if ch.is_ascii_digit() {
                    (format!("Digit{ch}"), ch as i32)
                } else {
                    (String::new(), 0)
                };
                return (display, code, vk);
            }
            (display, String::new(), 0)
        }
    }
}

pub(super) fn dispatch_key(
    session: &mut ChromiumSession,
    spec: &KeyInputSpec,
) -> Result<FrameSnapshot, CdpError> {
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
        session.send_cdp(
            "Input.dispatchKeyEvent",
            json!({ "type": "char", "text": text, "unmodifiedText": text, "modifiers": spec.modifiers }),
        )?;
    }
    session.send_cdp("Input.dispatchKeyEvent", key_msg("keyUp"))?;
    thread::sleep(Duration::from_millis(40));
    session.capture_frame()
}

pub(super) fn insert_text(
    session: &mut ChromiumSession,
    text: &str,
) -> Result<FrameSnapshot, CdpError> {
    tracing::debug!(len = text.len(), "browser cdp Input.insertText");
    session.send_cdp("Input.insertText", json!({ "text": text }))?;
    thread::sleep(Duration::from_millis(40));
    session.capture_frame()
}

impl ChromiumSession {
    pub(super) fn scroll_at(
        &mut self,
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
    ) -> Result<Option<FrameSnapshot>, CdpError> {
        if !x.is_finite() || !y.is_finite() || !dx.is_finite() || !dy.is_finite() {
            return Err(CdpError::Command("Invalid scroll event".to_owned()));
        }
        let cx = x.clamp(0.0, f64::from(self.viewport_width));
        let cy = y.clamp(0.0, f64::from(self.viewport_height));
        let t = super::cdp_pipe::INPUT_TIMEOUT;
        if let Err(err) = self.bus.send_command_timeout(
            Some(&self.session_id),
            "Input.dispatchMouseEvent",
            json!({ "type": "mouseWheel", "x": cx, "y": cy, "deltaX": dx, "deltaY": dy }),
            t,
        ) {
            if matches!(err, CdpError::Timeout(_)) {
                self.restart_screencast_if_active();
            }
            return Err(err);
        }
        // W54: when screencast is active, never block 180 ms per tick or fall back to a slow
        // captureScreenshot; return any already-ready screencast frame immediately and let the
        // 16 ms worker loop paint intermediate + final frames at frame rate.
        if self.screencast_active {
            return self.poll_screencast_frame(Duration::ZERO);
        }
        thread::sleep(Duration::from_millis(30));
        self.capture_frame_with_timeout(t).map(Some)
    }

    pub(super) fn click_at(&mut self, x: f64, y: f64) -> Result<FrameSnapshot, CdpError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(CdpError::Command("Invalid click coordinates".to_owned()));
        }
        for kind in ["mousePressed", "mouseReleased"] {
            self.send_cdp(
                "Input.dispatchMouseEvent",
                json!({ "type": kind, "x": x, "y": y, "button": "left", "clickCount": 1 }),
            )?;
        }
        thread::sleep(Duration::from_millis(120));
        self.capture_frame()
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
        FrameSnapshot {
            image_bytes,
            title: self.last_title.clone(),
            url: self.last_url.clone(),
            can_go_back: self.last_can_go_back,
            can_go_forward: self.last_can_go_forward,
            viewport_width: self.viewport_width,
            viewport_height: self.viewport_height,
            draw_width: (f64::from(self.viewport_width) * self.zoom)
                .round()
                .max(1.0) as f32,
            draw_height: (f64::from(self.viewport_height) * self.zoom)
                .round()
                .max(1.0) as f32,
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
        let deadline = std::time::Instant::now() + wait;
        let mut latest = self.audio.pending_screencast.take();
        for _ in 0..16 {
            let rem = if latest.is_some() {
                Duration::ZERO
            } else {
                deadline.saturating_duration_since(std::time::Instant::now())
            };
            let Some(msg) = self
                .bus
                .try_recv_session_event(&self.session_id, rem)
                .map_err(CdpError::Transport)?
            else {
                break;
            };
            if msg["method"].as_str() != Some("Page.screencastFrame") {
                self.handle_session_event(&msg);
                if latest.is_none() && std::time::Instant::now() >= deadline {
                    break;
                }
                continue;
            }
            super::media_guard::ack_screencast_frame(&self.bus, &self.session_id, &msg)?;
            latest = Some(msg);
        }
        let Some(msg) = latest else {
            return Ok(None);
        };
        let meta = msg.pointer("/params/metadata");
        // W55 (`w51_part_a` 480x80): reject transient clip-sized screencast frames emitted while
        // `Page.captureScreenshot { clip }` temporarily resizes the render widget.
        if let Some((dw, dh)) =
            meta.and_then(|m| Some((m["deviceWidth"].as_f64()?, m["deviceHeight"].as_f64()?)))
            && ((dw - f64::from(self.viewport_width)).abs() > 4.0
                || (dh - f64::from(self.viewport_height)).abs() > 4.0)
        {
            return Ok(None);
        }
        let scroll = meta.and_then(|meta| {
            let x = meta["scrollOffsetX"].as_f64()?.max(0.0);
            let y = meta["scrollOffsetY"].as_f64()?.max(0.0);
            Some((x, y))
        });
        if let Some(s) = scroll {
            self.audio.last_scroll = s;
        }
        let Some(b64) = msg.pointer("/params/data").and_then(Value::as_str) else {
            return Ok(None);
        };
        let Ok(bytes) = decode_capped_jpeg(b64) else {
            return Ok(None);
        };
        Ok(Some(self.build_frame_snapshot(bytes, scroll)))
    }

    pub(super) fn autofill_credentials(
        &mut self,
        expected_origin: &str,
        username: &str,
        password: &sage_browser::PasswordSecret,
    ) -> Result<(AutofillOutcome, Option<FrameSnapshot>), CdpError> {
        if self.sandbox.is_some() {
            return Err(CdpError::Command(
                "Autofill is disabled in sandboxed preview.".into(),
            ));
        }
        let frame_id = self.fetch_top_frame_id()?;
        let world = self.send_cdp(
            "Page.createIsolatedWorld",
            json!({ "frameId": frame_id, "worldName": "sage_autofill" }),
        )?;
        let context_id = world["executionContextId"]
            .as_i64()
            .ok_or_else(|| CdpError::Command("Failed to create isolated autofill world.".into()))?;
        let mut expr = build_autofill_script(expected_origin, username, password.expose())
            .map_err(CdpError::Command)?;
        let outcome = parse_autofill_outcome(&self.eval_in_context_wiped(context_id, &mut expr)?);
        if outcome.origin_mismatch {
            return Err(CdpError::Command(
                "Page origin changed before autofill; aborted for safety.".into(),
            ));
        }
        let snap = match self.capture_frame() {
            Ok(s) => Some(s),
            Err(_) if outcome.filled_password || outcome.filled_username => None,
            Err(err) => return Err(err),
        };
        Ok((outcome, snap))
    }

    fn eval_in_context_wiped(
        &mut self,
        context_id: i64,
        expression: &mut String,
    ) -> Result<Value, CdpError> {
        let id = self.bus.next_id();
        let sid_js = serde_json::to_string(&self.session_id)
            .map_err(|_| CdpError::Command("Failed to encode CDP session id.".into()))?;
        let encoded = encode_json_string_prealloc(expression.as_str());
        wipe_string(expression);
        let mut expr_js =
            encoded.map_err(|()| CdpError::Command("Failed to encode autofill script.".into()))?;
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
            return Err(CdpError::Command("Autofill script failed in page.".into()));
        }
        Ok(res["result"]["value"].clone())
    }
}
