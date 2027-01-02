//! CDP page navigation, native history stepping, and ready-state polling for `ChromiumSession`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use super::cdp_pipe::{CdpError, CdpPipeBus};
use super::chromium::{ChromiumSession, FrameSnapshot, MAX_SCREENSHOT_BYTES};
use super::fetch::validate_and_normalize_url;
use super::started_navigation::{NAV_TIMEOUT, navigation_timed_out};

pub(super) struct FaviconCapture {
    pub(super) bus: Arc<CdpPipeBus>,
    pub(super) session_id: String,
    pub(super) origin: String,
    pub(super) in_flight: Arc<AtomicBool>,
    pub(super) found: Arc<AtomicBool>,
}

fn is_real_nav_url(url: &str) -> bool {
    let u = url.trim();
    !u.is_empty() && !u.eq_ignore_ascii_case("about:blank")
}

impl ChromiumSession {
    fn send_nav_cdp(&self, method: &str, params: Value) -> Result<(), CdpError> {
        self.bus
            .send_command_timeout(Some(&self.session_id), method, params, NAV_TIMEOUT)
            .map(drop)
            .map_err(|err| match err {
                CdpError::Timeout(_) => navigation_timed_out(),
                other => other,
            })
    }

    pub(super) fn go_back(&mut self) -> Result<FrameSnapshot, CdpError> {
        self.step_history(-1)
    }

    pub(super) fn go_forward(&mut self) -> Result<FrameSnapshot, CdpError> {
        self.step_history(1)
    }

    pub(super) fn step_history(&mut self, delta: isize) -> Result<FrameSnapshot, CdpError> {
        if self.sandbox.is_some() {
            return Err(CdpError::Command(
                "History disabled in sandboxed preview.".into(),
            ));
        }
        let hist = self.send_cdp("Page.getNavigationHistory", json!({}))?;
        let idx = hist["currentIndex"].as_i64().unwrap_or(0) as isize;
        let entries = hist["entries"]
            .as_array()
            .ok_or_else(|| CdpError::Command("Missing history".into()))?;
        let mut target = idx + delta;
        let step = if delta < 0 { -1 } else { 1 };
        while target >= 0 && (target as usize) < entries.len() {
            if is_real_nav_url(entries[target as usize]["url"].as_str().unwrap_or("")) {
                break;
            }
            target += step;
        }
        if target < 0 || target as usize >= entries.len() {
            self.bus.end_leaving(&self.session_id);
            return self.capture_frame();
        }
        let id = entries[target as usize]["id"]
            .as_i64()
            .ok_or_else(|| CdpError::Command("Missing id".into()))?;
        self.go_to_history_entry(id)
    }

    pub(super) fn go_to_history_entry(&mut self, entry_id: i64) -> Result<FrameSnapshot, CdpError> {
        if self.sandbox.is_some() {
            return Err(CdpError::Command(
                "History disabled in sandboxed preview.".into(),
            ));
        }
        self.drain_and_process_events();
        self.send_nav_cdp(
            "Page.navigateToHistoryEntry",
            json!({ "entryId": entry_id }),
        )?;
        self.wait_for_ready();
        self.drain_and_process_events();
        self.capture_frame()
    }

    pub(super) fn list_nav_history(
        &mut self,
        forward: bool,
    ) -> Result<Vec<super::context_menu::NavHistoryEntry>, CdpError> {
        if self.sandbox.is_some() {
            return Ok(Vec::new());
        }
        let hist = self.send_cdp("Page.getNavigationHistory", json!({}))?;
        let idx = hist["currentIndex"].as_u64().unwrap_or(0) as usize;
        let Some(entries) = hist["entries"].as_array() else {
            return Ok(Vec::new());
        };
        let iter: Vec<&Value> = if forward {
            entries.iter().skip(idx + 1).collect()
        } else {
            entries.iter().take(idx).rev().collect()
        };
        Ok(iter
            .into_iter()
            .filter_map(|e| {
                let id = e["id"].as_i64()?;
                let url = e["url"].as_str().unwrap_or("").trim().to_owned();
                if !is_real_nav_url(&url) {
                    return None;
                }
                let title = e["title"].as_str().unwrap_or("").to_owned();
                Some(super::context_menu::NavHistoryEntry { id, title, url })
            })
            .take(12)
            .collect())
    }

    pub(super) fn page_context_hit_test(
        &mut self,
        x: f64,
        y: f64,
    ) -> Result<super::context_menu::PageContextHit, CdpError> {
        if self.sandbox.is_some() || !x.is_finite() || !y.is_finite() {
            return Ok(Default::default());
        }
        let expr = format!(
            "(() => {{ \
              const el = document.elementFromPoint({x:.2}, {y:.2}); \
              const a = el && el.closest ? el.closest('a[href]') : null; \
              const sel = (window.getSelection ? String(window.getSelection()) : '').trim().slice(0, 2000); \
              return {{ link: a ? (a.href || '') : '', sel }}; \
            }})()"
        );
        let Ok(val) = self.eval_isolated_or_main(&expr) else {
            return Ok(Default::default());
        };
        let link_url = val["link"]
            .as_str()
            .map(str::trim)
            .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
            .map(str::to_owned);
        let selected_text = val["sel"].as_str().unwrap_or("").to_owned();
        Ok(super::context_menu::PageContextHit {
            link_url,
            selected_text,
        })
    }

    pub(super) fn trigger_link_download(&mut self, href: &str) -> Result<(), CdpError> {
        if self.sandbox.is_some() {
            return Ok(());
        }
        let normalized = validate_and_normalize_url(href)
            .map_err(|err| CdpError::Command(err.public_message()))?;
        let encoded = serde_json::to_string(normalized.as_str())
            .map_err(|_| CdpError::Command("Invalid download link".into()))?;
        let expr = format!(
            "(() => {{ const a = document.createElement('a'); a.href = {encoded}; a.download = ''; a.rel = 'noopener'; document.body.appendChild(a); a.click(); a.remove(); }})()"
        );
        let _ = self.send_cdp(
            "Runtime.evaluate",
            json!({ "expression": expr, "userGesture": true }),
        )?;
        Ok(())
    }

    pub(super) fn reload(&mut self) -> Result<FrameSnapshot, CdpError> {
        self.drain_and_process_events();
        self.send_nav_cdp("Page.reload", json!({ "ignoreCache": false }))?;
        self.wait_for_ready();
        self.drain_and_process_events();
        self.capture_frame()
    }

    pub(super) fn stop_loading(&mut self) -> Result<(), CdpError> {
        let _ = self.send_cdp("Page.stopLoading", json!({}))?;
        Ok(())
    }

    pub(super) fn read_nav_state_timeout(
        &mut self,
        timeout: Duration,
    ) -> Result<(String, String, bool, bool), CdpError> {
        let hist = self.bus.send_command_timeout(
            Some(&self.session_id),
            "Page.getNavigationHistory",
            json!({}),
            timeout,
        )?;
        let idx = hist["currentIndex"].as_u64().unwrap_or(0) as usize;
        let entries = hist["entries"].as_array().map_or(&[][..], Vec::as_slice);
        let cur = entries.get(idx);
        let field = |k| cur.and_then(|v| v[k].as_str()).unwrap_or("").to_owned();
        let has_real = |slice: &[Value]| {
            slice
                .iter()
                .any(|e| is_real_nav_url(e["url"].as_str().unwrap_or("")))
        };
        let (title, url, back, fwd) = (
            field("title"),
            field("url"),
            has_real(&entries[..idx.min(entries.len())]),
            idx < entries.len() && has_real(&entries[idx + 1..]),
        );
        // P2-6: read error-page state from cached `Page.frameNavigated` events (zero extra RPC).
        let is_error_page = self.audio.top_frame_is_error;
        let title = if is_error_page {
            // P3-6 & P3-12: read Chromium's net-error `h1` once per error URL and cache it so
            // subsequent `read_nav_state` polls add zero `Runtime.evaluate` RPCs.
            if let Some((cached_url, cached_h1)) = &self.last_error_h1
                && cached_url == &url
            {
                cached_h1.clone()
            } else {
                let h1 = self
                    .bus
                    .send_command_timeout(
                        Some(&self.session_id),
                        "Runtime.evaluate",
                        json!({ "expression": "(document.querySelector('h1')?.innerText || '').trim()", "returnByValue": true }),
                        timeout,
                    )
                    .ok()
                    .and_then(|v| {
                        v["result"]["value"]
                            .as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                    })
                    .unwrap_or(title);
                self.last_error_h1 = Some((url.clone(), h1.clone()));
                h1
            }
        } else {
            self.last_error_h1 = None;
            title
        };
        self.audio.nav_meta_dirty = false;
        self.audio.title_dirty = false;
        self.last_title.clone_from(&title);
        if is_real_nav_url(&url) || !self.last_url.is_empty() {
            self.last_url.clone_from(&url);
        }
        self.last_can_go_back = back;
        self.last_can_go_forward = fwd;
        self.last_is_error_page = is_error_page;
        Ok((title, url, back, fwd))
    }

    /// Prepares a non-blocking off-worker favicon capture task (`P2-6`), capped at 1 in-flight
    /// capture per tab and at most 2 attempts per page until its
    /// origin has an icon, so worker input never blocks.
    pub(super) fn prepare_favicon_capture(&mut self, url: &str) -> Option<FaviconCapture> {
        if self.sandbox.is_some() || self.last_is_error_page {
            return None;
        }
        let origin = super::clear_data::origin_of_url(url)?;
        if self.favicon_found.0 != origin {
            self.favicon_found = (origin.clone(), Default::default());
        }
        let page = self.audio.top_frame_nav_gen;
        if self.favicon_attempts.0 != page {
            self.favicon_attempts = (page, 0);
        }
        let found = &self.favicon_found.1;
        if found.load(Ordering::Acquire)
            || self.favicon_attempts.1 >= 2
            || self.favicon_in_flight.swap(true, Ordering::AcqRel)
        {
            return None;
        }
        self.favicon_attempts.1 += 1;
        Some(FaviconCapture {
            bus: Arc::clone(&self.bus),
            session_id: self.session_id.clone(),
            origin,
            in_flight: Arc::clone(&self.favicon_in_flight),
            found: Arc::clone(found),
        })
    }

    pub(super) fn fetch_top_frame_id(&mut self) -> Result<String, CdpError> {
        let tree = self.send_cdp("Page.getFrameTree", json!({}))?;
        tree.pointer("/frameTree/frame/id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| CdpError::Command("Failed to resolve top browser frame.".into()))
            .map(str::to_owned)
    }
}

pub(super) fn decode_capped_jpeg(b64: &str) -> Result<Vec<u8>, CdpError> {
    let bytes = STANDARD
        .decode(b64)
        .map_err(|e| CdpError::Command(format!("Failed to decode screenshot JPEG: {e}")))?;
    if bytes.len() > MAX_SCREENSHOT_BYTES {
        return Err(CdpError::Command(
            "Captured screenshot exceeds 16 MiB cap".into(),
        ));
    }
    Ok(bytes)
}

/// Parses `(width, height)` from a JPEG SOF marker without decoding pixel buffers (`W55-P2-1`).
pub(super) fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut i = 2;
    while i + 1 < bytes.len() {
        while i < bytes.len() && bytes[i] != 0xFF {
            i += 1;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        if matches!(marker, 0x00 | 0x01 | 0xD0..=0xD8) {
            continue;
        }
        if matches!(marker, 0xD9 | 0xDA) || i + 2 > bytes.len() {
            break;
        }
        let len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if len < 2 || i + len > bytes.len() {
            break;
        }
        if matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        ) && len >= 7
        {
            let h = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
            let w = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
            return (w > 0 && h > 0).then_some((w, h));
        }
        i += len;
    }
    None
}
