//! CDP page navigation, native history stepping, and ready-state polling for `ChromiumSession`.

use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use super::cdp_pipe::CdpError;
use super::chromium::{ChromiumSession, FrameSnapshot};
use super::fetch::validate_and_normalize_url;

impl ChromiumSession {
    fn send_nav_cdp(&self, method: &str, params: Value) -> Result<Value, CdpError> {
        self.bus
            .send_command_timeout(
                Some(&self.session_id),
                method,
                params,
                Duration::from_secs(30),
            )
            .map_err(|err| {
                if err.is_transport() && !self.bus.is_closed() {
                    CdpError::Command("Navigation failed: net::ERR_TIMED_OUT".into())
                } else {
                    err
                }
            })
    }

    pub(super) fn navigate(&mut self, url: &str) -> Result<FrameSnapshot, CdpError> {
        let normalized = validate_and_normalize_url(url).map_err(CdpError::Command)?;
        if self
            .sandbox
            .as_ref()
            .is_some_and(|cfg| cfg.allowed_url != normalized.as_str())
        {
            return Err(CdpError::Command(
                "Navigation blocked in sandboxed preview.".into(),
            ));
        }
        let nav = self.send_nav_cdp("Page.navigate", json!({ "url": normalized.as_str() }))?;
        if let Some(err) = nav
            .get("errorText")
            .and_then(Value::as_str)
            .filter(|e| !e.is_empty())
        {
            return Err(CdpError::Command(format!("Navigation failed: {err}")));
        }
        self.wait_for_ready();
        self.drain_and_process_events();
        self.capture_frame()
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
        let target = idx + delta;
        if target < 0 || target as usize >= entries.len() {
            return self.capture_frame();
        }
        let id = entries[target as usize]["id"]
            .as_i64()
            .ok_or_else(|| CdpError::Command("Missing id".into()))?;
        self.send_nav_cdp("Page.navigateToHistoryEntry", json!({ "entryId": id }))?;
        self.wait_for_ready();
        self.drain_and_process_events();
        self.capture_frame()
    }

    pub(super) fn reload(&mut self) -> Result<FrameSnapshot, CdpError> {
        self.send_nav_cdp("Page.reload", json!({ "ignoreCache": false }))?;
        self.wait_for_ready();
        self.drain_and_process_events();
        self.capture_frame()
    }

    pub(super) fn stop_loading(&mut self) -> Result<(), CdpError> {
        let _ = self.send_cdp("Page.stopLoading", json!({}))?;
        Ok(())
    }

    pub(super) fn wait_for_ready(&mut self) {
        for _ in 0..24 {
            self.drain_and_process_events();
            thread::sleep(Duration::from_millis(50));
            match self.eval_value("document.readyState") {
                Ok(v) if v.as_str() == Some("complete") => {
                    thread::sleep(Duration::from_millis(40));
                    return;
                }
                Ok(v) if v.as_str() == Some("interactive") => {
                    thread::sleep(Duration::from_millis(80));
                    return;
                }
                Err(err) if err.is_transport() => return,
                _ => {}
            }
        }
    }

    pub(super) fn read_nav_state(&mut self) -> Result<(String, String, bool, bool), CdpError> {
        let hist = match self.send_cdp("Page.getNavigationHistory", json!({})) {
            Ok(h) => h,
            Err(e) if e.is_transport() => return Err(e),
            Err(_) => return Ok((String::new(), String::new(), false, false)),
        };
        let idx = hist["currentIndex"].as_u64().unwrap_or(0) as usize;
        let entries = hist["entries"].as_array();
        let cur = entries.and_then(|e| e.get(idx));
        let field = |k| cur.and_then(|v| v[k].as_str()).unwrap_or("").to_owned();
        let (title, url, back, fwd) = (
            field("title"),
            field("url"),
            idx > 0,
            idx + 1 < entries.map_or(0, Vec::len),
        );
        let is_error_page = self
            .send_cdp("Page.getFrameTree", json!({}))
            .ok()
            .is_some_and(|tree| {
                let frame = tree.pointer("/frameTree/frame");
                let has_unreachable = frame
                    .and_then(|f| f.get("unreachableUrl"))
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty());
                let frame_url = frame
                    .and_then(|f| f.get("url"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                has_unreachable || frame_url.starts_with("chrome-error://")
            });
        self.last_title.clone_from(&title);
        self.last_url.clone_from(&url);
        self.last_can_go_back = back;
        self.last_can_go_forward = fwd;
        self.last_is_error_page = is_error_page;
        Ok((title, url, back, fwd))
    }

    pub(super) fn maybe_capture_favicon(&mut self, url: &str) -> Option<(String, Vec<u8>)> {
        if self.sandbox.is_some() || self.last_is_error_page {
            return None;
        }
        let origin = super::clear_data::origin_of_url(url)?;
        if self.last_favicon_origin.as_deref() == Some(origin.as_str()) {
            return None;
        }
        let attempts = match &self.favicon_attempts {
            Some((prev, n)) if prev == &origin => *n,
            _ => 0,
        };
        if attempts >= 2 {
            return None;
        }
        self.favicon_attempts = Some((origin.clone(), attempts + 1));
        let res = self
            .send_cdp(
                "Runtime.evaluate",
                json!({
                    "expression": super::favicons::FAVICON_CAPTURE_JS,
                    "awaitPromise": true,
                    "returnByValue": true,
                }),
            )
            .ok()?;
        let data_url = res.pointer("/result/value").and_then(Value::as_str)?;
        let png = super::favicons::decode_admitted_favicon_data_url(data_url)?;
        self.last_favicon_origin = Some(origin.clone());
        Some((origin, png))
    }
}
