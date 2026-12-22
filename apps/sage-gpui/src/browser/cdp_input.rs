//! GPUI keyboard input, scroll, and live CDP screencast methods for `ChromiumSession`.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use gpui::{Image, ImageFormat, KeyDownEvent, RenderImage, SvgRenderer};
use serde_json::{Value, json};

use super::chromium::{CdpError, ChromiumSession, FrameSnapshot};
use super::chromium_nav::{decode_capped_jpeg, jpeg_dimensions};

#[derive(Clone)]
pub(super) struct LiveFrame {
    pub image: Arc<RenderImage>,
    pub jpeg_bytes: Option<Arc<[u8]>>,
    pub title: String,
    pub url: String,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub draw_width: f32,
    pub draw_height: f32,
    pub edge_bg: Option<gpui::Rgba>,
    pub is_error_page: bool,
    pub same_document: bool,
    pub scroll_offset: Option<(f64, f64)>,
    pub nav_gen: u64,
}

impl LiveFrame {
    pub(super) fn decode(s: FrameSnapshot, svg: &SvgRenderer) -> Result<Self, String> {
        let mut jpeg_bytes =
            super::snapshot_cache::retain_snapshot_jpeg(&s.url, s.is_error_page, &s.image_bytes);
        let raw_oversized = !s.is_error_page
            && jpeg_bytes.is_none()
            && !s.image_bytes.is_empty()
            && super::snapshot_cache::is_cacheable_snapshot_url(&s.url);
        let image = Image::from_bytes(ImageFormat::Jpeg, s.image_bytes)
            .to_image_data(svg.clone())
            .map_err(|e| format!("Screenshot decode failed: {e}"))?;
        if raw_oversized && let Some(bgra) = image.as_bytes(0) {
            let sz = image.size(0);
            let target_edge = s.viewport_width.max(s.viewport_height);
            jpeg_bytes = sage_workbench_store::encode_bgra_snapshot_jpeg(
                bgra,
                u32::from(sz.width),
                u32::from(sz.height),
                target_edge,
                super::snapshot_cache::MAX_SNAPSHOT_JPEG_BYTES,
            )
            .map(Arc::from);
        }
        let draw_w = s.draw_width.max(1.0);
        let draw_h = s.draw_height.max(1.0);
        let edge_bg = sample_right_edge_bg(&image, s.viewport_width);
        Ok(Self {
            image,
            jpeg_bytes,
            title: s.title,
            url: s.url,
            can_go_back: s.can_go_back,
            can_go_forward: s.can_go_forward,
            viewport_width: s.viewport_width,
            viewport_height: s.viewport_height,
            draw_width: draw_w,
            draw_height: draw_h,
            edge_bg,
            is_error_page: s.is_error_page,
            same_document: s.same_document,
            scroll_offset: s.scroll_offset,
            nav_gen: s.nav_gen,
        })
    }
}

fn sample_right_edge_bg(img: &RenderImage, css_width: u32) -> Option<gpui::Rgba> {
    let (sz, bgra) = (img.size(0), img.as_bytes(0)?);
    let (w, h) = (u32::from(sz.width) as usize, u32::from(sz.height) as usize);
    if w < 4 || h < 8 || bgra.len() < w * h * 4 {
        return None;
    }
    let scale = (w as f64 / f64::from(css_width.max(1))).clamp(0.5, 4.0);
    let x = w
        .saturating_sub(((24.0 * scale).round() as usize).max(2))
        .min(w - 1);
    let (mut r, mut g, mut b) = ([0u8; 7], [0u8; 7], [0u8; 7]);
    for i in 0..7 {
        let o = (((i + 1) * h) / 8 * w + x) * 4;
        (b[i], g[i], r[i]) = (bgra[o], bgra[o + 1], bgra[o + 2]);
    }
    for ch in [&mut r, &mut g, &mut b] {
        ch.sort_unstable();
    }
    Some(gpui::Rgba {
        r: f32::from(r[3]) / 255.0,
        g: f32::from(g[3]) / 255.0,
        b: f32::from(b[3]) / 255.0,
        a: 1.0,
    })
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
        let (button, buttons) = if kind == "mouseMoved" && click_count == 0 {
            ("none", 0)
        } else {
            ("left", i32::from(kind != "mouseReleased"))
        };
        let params = json!({ "type": kind, "x": x, "y": y, "button": button, "buttons": buttons, "clickCount": click_count });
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
        if latest.as_ref().is_some_and(|m| self.is_settle_echo(m)) {
            latest = None;
        }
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
            if !self.is_settle_echo(&msg) {
                latest = Some(msg);
            }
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
        // W56-P3-5: drop truncated frames by validating decoded JPEG dimensions against
        // `PhysicalViewport` (so 50% zoom frames are never dropped against raw CSS width).
        // W57-P2-2 scope cut: above 100% zoom Chromium screencasts at host DSF (`css * host_dsf`),
        // never the emulated `DPR x zoom`, and every `captureScreenshot` echoes 2-3 screencast
        // frames, so no capture runs from this frame path; zoom/resize settle captures stay in
        // `set_viewport`.
        if let Some((jw, jh)) = jpeg_dimensions(&bytes) {
            let phys = self.physical_viewport();
            if jw < (phys.physical_width / 2).max(160) || jh < (phys.physical_height / 2).max(120) {
                return Ok(None);
            }
        }
        Ok(Some(self.build_frame_snapshot(bytes, scroll)))
    }
}
