//! CDP page navigation, native history stepping, and ready-state polling for `ChromiumSession`.

use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use super::cdp_pipe::CdpError;
use super::chromium::{ChromiumSession, FrameSnapshot};
use super::fetch::validate_and_normalize_url;

pub(super) enum NavOutcome {
    Committed(FrameSnapshot),
    DownloadStarted,
}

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

    pub(super) fn navigate(&mut self, url: &str) -> Result<NavOutcome, CdpError> {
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
        let prev_dl = super::downloads::download_begin_seq();
        let nav = self.send_nav_cdp("Page.navigate", json!({ "url": normalized.as_str() }))?;
        if let Some(err) = nav
            .get("errorText")
            .and_then(Value::as_str)
            .filter(|e| !e.is_empty())
        {
            if err == "net::ERR_ABORTED" {
                let fid = nav
                    .get("frameId")
                    .and_then(Value::as_str)
                    .or(self.audio.top_frame_id.as_deref())
                    .map(str::to_owned);
                for _ in 0..20 {
                    self.drain_and_process_events();
                    if super::downloads::has_download_for_navigation(
                        prev_dl,
                        fid.as_deref(),
                        normalized.as_str(),
                    ) {
                        return Ok(NavOutcome::DownloadStarted);
                    }
                    thread::sleep(Duration::from_millis(20));
                }
            }
            return Err(CdpError::Command(format!("Navigation failed: {err}")));
        }
        self.wait_for_ready();
        self.drain_and_process_events();
        self.capture_frame().map(NavOutcome::Committed)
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
            let u = entries[target as usize]["url"]
                .as_str()
                .unwrap_or("")
                .trim();
            if !u.is_empty() && !u.eq_ignore_ascii_case("about:blank") {
                break;
            }
            target += step;
        }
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

    pub(super) fn go_to_history_entry(&mut self, entry_id: i64) -> Result<FrameSnapshot, CdpError> {
        if self.sandbox.is_some() {
            return Err(CdpError::Command(
                "History disabled in sandboxed preview.".into(),
            ));
        }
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
                if url.is_empty() || url.eq_ignore_ascii_case("about:blank") {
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

    pub(super) fn reload(&mut self) -> Result<FrameSnapshot, CdpError> {
        self.send_nav_cdp("Page.reload", json!({ "ignoreCache": false }))?;
        self.wait_for_ready();
        self.drain_and_process_events();
        self.capture_frame()
    }

    pub(super) fn apply_normal_chrome_user_agent(&mut self) {
        if let Ok(ver) = self.bus.send_command(None, "Browser.getVersion", json!({}))
            && let Some(raw_ua) = ver["userAgent"].as_str().filter(|s| !s.is_empty())
        {
            let ua = super::chromium_launch::normalize_browser_user_agent(raw_ua);
            let full = ua
                .split("Chrome/")
                .nth(1)
                .and_then(|r| r.split_whitespace().next())
                .filter(|v| !v.is_empty())
                .unwrap_or("136.0.0.0");
            let major = full
                .split('.')
                .next()
                .filter(|m| !m.is_empty())
                .unwrap_or("136");
            #[cfg(target_os = "windows")]
            let (platform, pver, arch) = ("Windows", "15.0.0", "x86");
            #[cfg(target_os = "macos")]
            let (platform, pver, arch) = ("macOS", "14.0.0", "arm");
            #[cfg(all(unix, not(target_os = "macos")))]
            let (platform, pver, arch) = ("Linux", "6.0.0", "x86");
            let params = json!({
                "userAgent": ua,
                "userAgentMetadata": {
                    "brands": [
                        { "brand": "Google Chrome", "version": major },
                        { "brand": "Chromium", "version": major },
                        { "brand": "Not=A?Brand", "version": "24" }
                    ],
                    "fullVersionList": [
                        { "brand": "Google Chrome", "version": full },
                        { "brand": "Chromium", "version": full },
                        { "brand": "Not=A?Brand", "version": "24.0.0.0" }
                    ],
                    "fullVersion": full,
                    "platform": platform, "platformVersion": pver,
                    "architecture": arch, "model": "", "mobile": false, "bitness": "64", "wow64": false
                }
            });
            self.ua_override_params = Some(params.clone());
            let _ = self.send_cdp("Emulation.setUserAgentOverride", params);
        }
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
                    .send_cdp(
                        "Runtime.evaluate",
                        json!({
                            "expression": "(document.querySelector('h1')?.innerText || '').trim()",
                            "returnByValue": true,
                        }),
                    )
                    .ok()
                    .and_then(|v| {
                        v.pointer("/result/value")
                            .and_then(Value::as_str)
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
        self.last_title.clone_from(&title);
        self.last_url.clone_from(&url);
        self.last_can_go_back = back;
        self.last_can_go_forward = fwd;
        self.last_is_error_page = is_error_page;
        Ok((title, url, back, fwd))
    }

    /// Prepares a non-blocking off-worker favicon capture task (`P2-6`), capped at 1 in-flight
    /// capture per tab and at most 2 attempts per origin so worker input never blocks.
    pub(super) fn prepare_favicon_capture(
        &mut self,
        url: &str,
    ) -> Option<(
        std::sync::Arc<super::cdp_pipe::CdpPipeBus>,
        String,
        String,
        std::sync::Arc<std::sync::atomic::AtomicBool>,
    )> {
        use std::sync::atomic::Ordering;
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
        if attempts >= 2 || self.favicon_in_flight.swap(true, Ordering::AcqRel) {
            return None;
        }
        self.favicon_attempts = Some((origin.clone(), attempts + 1));
        self.last_favicon_origin = Some(origin.clone());
        Some((
            std::sync::Arc::clone(&self.bus),
            self.session_id.clone(),
            origin,
            std::sync::Arc::clone(&self.favicon_in_flight),
        ))
    }

    /// Drains any buffered pre-change `Page.screencastFrame` events (acking them so Chromium keeps
    /// streaming) while still handling non-screencast session events (`JJ1`, `JJ2`).
    pub(super) fn drain_stale_screencast_frames(&mut self) {
        for _ in 0..32 {
            let Ok(Some(msg)) = self
                .bus
                .try_recv_session_event(&self.session_id, std::time::Duration::ZERO)
            else {
                break;
            };
            if msg["method"].as_str() == Some("Page.screencastFrame") {
                if let Some(sid) = msg.pointer("/params/sessionId").and_then(Value::as_i64) {
                    let _ = self.ack_screencast_frame(sid);
                }
            } else {
                let _ = self.handle_session_event(&msg);
            }
        }
    }
}
