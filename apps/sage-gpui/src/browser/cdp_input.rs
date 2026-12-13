//! GPUI keyboard input, scroll, and live CDP screencast methods for `ChromiumSession`.

use std::fmt::Write as _;
use std::thread;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use gpui::{Image, ImageFormat, KeyDownEvent, RenderImage, SvgRenderer};
use serde_json::{Value, json};
use std::sync::Arc;

use super::cdp_ws::wipe_string;
use super::chromium::{CdpError, ChromiumSession, FrameSnapshot, MAX_SCREENSHOT_BYTES};
use super::dom_scripts::{
    AutofillOutcome, build_autofill_script, encode_json_string_prealloc, parse_autofill_outcome,
};

pub(super) struct LiveFrame {
    pub image: Arc<RenderImage>,
    pub title: String,
    pub url: String,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub viewport_width: u32,
    pub viewport_height: u32,
}

impl LiveFrame {
    pub(super) fn decode(s: FrameSnapshot, svg: &SvgRenderer) -> Result<Self, String> {
        let fmt = if s.is_jpeg {
            ImageFormat::Jpeg
        } else {
            ImageFormat::Png
        };
        let image = Image::from_bytes(fmt, s.image_bytes)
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
        if self.seq == nav_seq {
            self.dx = (self.dx + dx).clamp(-MAX_SCROLL_DELTA, MAX_SCROLL_DELTA);
            self.dy = (self.dy + dy).clamp(-MAX_SCROLL_DELTA, MAX_SCROLL_DELTA);
        } else {
            self.seq = nav_seq;
            self.dx = dx.clamp(-MAX_SCROLL_DELTA, MAX_SCROLL_DELTA);
            self.dy = dy.clamp(-MAX_SCROLL_DELTA, MAX_SCROLL_DELTA);
        }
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
    let mut modifiers = 0u8;
    if m.alt {
        modifiers |= 1;
    }
    if m.control {
        modifiers |= 2;
    }
    if m.platform {
        modifiers |= 4;
    }
    if m.shift {
        modifiers |= 8;
    }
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

impl ChromiumSession {
    pub(super) fn dispatch_key(&mut self, spec: &KeyInputSpec) -> Result<FrameSnapshot, CdpError> {
        let (cdp_key, code, vk) = cdp_key_mapping(&spec.key, spec.text.as_deref());
        self.send_cdp(
            "Input.dispatchKeyEvent",
            json!({
                "type": "rawKeyDown",
                "key": cdp_key,
                "code": code,
                "windowsVirtualKeyCode": vk,
                "nativeVirtualKeyCode": vk,
                "modifiers": spec.modifiers,
            }),
        )?;
        if let Some(ref text) = spec.text
            && !text.is_empty()
        {
            self.send_cdp(
                "Input.dispatchKeyEvent",
                json!({
                    "type": "char",
                    "text": text,
                    "unmodifiedText": text,
                    "modifiers": spec.modifiers,
                }),
            )?;
        }
        self.send_cdp(
            "Input.dispatchKeyEvent",
            json!({
                "type": "keyUp",
                "key": cdp_key,
                "code": code,
                "windowsVirtualKeyCode": vk,
                "nativeVirtualKeyCode": vk,
                "modifiers": spec.modifiers,
            }),
        )?;
        thread::sleep(Duration::from_millis(40));
        self.capture_frame()
    }

    pub(super) fn scroll_at(
        &mut self,
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
    ) -> Result<FrameSnapshot, CdpError> {
        if !x.is_finite() || !y.is_finite() || !dx.is_finite() || !dy.is_finite() {
            return Err(CdpError::Command("Invalid scroll event".to_owned()));
        }
        let cx = x.clamp(0.0, f64::from(self.viewport_width));
        let cy = y.clamp(0.0, f64::from(self.viewport_height));
        self.send_cdp(
            "Input.dispatchMouseEvent",
            json!({ "type": "mouseWheel", "x": cx, "y": cy, "deltaX": dx, "deltaY": dy }),
        )?;
        thread::sleep(Duration::from_millis(50));
        self.capture_frame()
    }

    pub(super) fn start_screencast(&mut self) -> Result<(), CdpError> {
        self.send_cdp(
            "Page.startScreencast",
            json!({
                "format": "jpeg",
                "quality": 75,
                "maxWidth": self.viewport_width,
                "maxHeight": self.viewport_height,
                "everyNthFrame": 1,
            }),
        )?;
        self.screencast_active = true;
        Ok(())
    }

    pub(super) fn stop_screencast(&mut self) -> Result<(), CdpError> {
        if !self.screencast_active {
            return Ok(());
        }
        self.screencast_active = false;
        self.send_cdp("Page.stopScreencast", json!({})).map(|_| ())
    }

    pub(super) fn poll_screencast_frame(
        &mut self,
        wait: Duration,
    ) -> Result<Option<FrameSnapshot>, CdpError> {
        let Some(raw) = self.ws.try_recv_text(wait).map_err(CdpError::Transport)? else {
            return Ok(None);
        };
        let msg: Value = serde_json::from_str(&raw)
            .map_err(|e| CdpError::Transport(format!("Bad CDP JSON: {e}")))?;
        if msg["method"].as_str() != Some("Page.screencastFrame") {
            return Ok(None);
        }
        if let Some(sid) = msg.pointer("/params/sessionId").and_then(Value::as_i64) {
            self.ack_screencast_frame(sid)?;
        }
        let Some(b64) = msg.pointer("/params/data").and_then(Value::as_str) else {
            return Ok(None);
        };
        let bytes = STANDARD
            .decode(b64)
            .map_err(|e| CdpError::Command(format!("Failed to decode screencast frame: {e}")))?;
        if bytes.len() > MAX_SCREENSHOT_BYTES {
            return Ok(None);
        }
        Ok(Some(FrameSnapshot {
            image_bytes: bytes,
            is_jpeg: true,
            title: self.last_title.clone(),
            url: self.last_url.clone(),
            can_go_back: self.last_can_go_back,
            can_go_forward: self.last_can_go_forward,
            viewport_width: self.viewport_width,
            viewport_height: self.viewport_height,
        }))
    }

    pub(super) fn autofill_credentials(
        &mut self,
        expected_origin: &str,
        username: &str,
        password: &sage_browser::PasswordSecret,
    ) -> Result<(AutofillOutcome, Option<FrameSnapshot>), CdpError> {
        let tree = self.send_cdp("Page.getFrameTree", json!({}))?;
        let frame_id = tree
            .pointer("/frameTree/frame/id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| CdpError::Command("Failed to resolve top browser frame.".into()))?
            .to_owned();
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
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let encoded = encode_json_string_prealloc(expression.as_str());
        wipe_string(expression);
        let mut expr_js =
            encoded.map_err(|()| CdpError::Command("Failed to encode autofill script.".into()))?;
        let mut payload = String::with_capacity(expr_js.len() + 128);
        let _ = write!(
            payload,
            r#"{{"id":{id},"method":"Runtime.evaluate","params":{{"contextId":{context_id},"expression":{expr_js},"returnByValue":true}}}}"#
        );
        wipe_string(&mut expr_js);
        let res = self.send_cdp_sensitive(id, "Runtime.evaluate", &mut payload)?;
        if res.get("exceptionDetails").is_some() {
            return Err(CdpError::Command("Autofill script failed in page.".into()));
        }
        Ok(res["result"]["value"].clone())
    }
}
