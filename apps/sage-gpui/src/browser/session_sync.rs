//! Live-frame commit, browsing history/favicon recording, and tab metadata synchronization.

use gpui::Context;

use super::worker::WorkerCommand;
use super::{BrowserPane, DeviceViewport, EngineSurface, LiveFrame};

pub(super) type MeasuredLayoutCell = std::rc::Rc<std::cell::Cell<Option<(u32, u32, u32)>>>;

pub(super) fn notify_bounds_change(
    bounds: gpui::Bounds<gpui::Pixels>,
    window: &mut gpui::Window,
    measured_layout: &MeasuredLayoutCell,
    entity: &gpui::Entity<BrowserPane>,
    pending_wake: bool,
    cx: &mut gpui::App,
) {
    let w = f32::from(bounds.size.width).round().max(0.0) as u32;
    let h = f32::from(bounds.size.height).round().max(0.0) as u32;
    let scale_x100 = (window.scale_factor() * 100.0).round().max(100.0) as u32;
    if w < 160 || h < 160 {
        return;
    }
    let key = (w, h, scale_x100);
    let ent = entity.clone();
    if measured_layout.get() != Some(key) {
        measured_layout.set(Some(key));
        let scale = f64::from(scale_x100) / 100.0;
        window.defer(cx, move |_, cx| {
            ent.update(cx, |p, cx| p.on_measured_bounds_changed(scale, cx));
        });
    } else if pending_wake {
        window.defer(cx, move |_, cx| {
            ent.update(cx, |p, cx| p.flush_pending_wake_capture(cx));
        });
    }
}

impl BrowserPane {
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if !visible {
            self.resize_task = None;
            self.resize_trailing_pending = false;
            self.pending_wake_capture = false;
            self.flush_pending_history_title(cx);
        }
        if !visible && self.url_dirty {
            self.url_dirty = false;
            self.url_focused = false;
            if let Some(url) = self.current_url.clone() {
                let show_full = self.state.read(cx).browser_prefs.show_full_url;
                self.pending_url_sync = Some(super::omnibox::format_display_url(&url, show_full));
            }
        }
        if self.worker.is_some() && !self.standby {
            if visible {
                if !self.frozen {
                    if let Some(w) = &self.worker {
                        w.submit_command(self.nav_seq, WorkerCommand::SetScreencast(true));
                    }
                    self.sync_stale_viewport_immediately(cx);
                }
            } else if let Some(w) = &self.worker {
                w.submit_command(self.nav_seq, WorkerCommand::SetScreencast(false));
            }
        }
        cx.notify();
    }

    pub fn set_frozen(&mut self, frozen: bool, cx: &mut Context<Self>) {
        if self.frozen == frozen {
            return;
        }
        self.frozen = frozen;
        if frozen {
            self.pending_wake_capture = false;
        }
        if let Some(worker) = &self.worker {
            worker.submit_command(self.nav_seq, WorkerCommand::SetFrozen(frozen));
            if !frozen && self.visible && !self.standby {
                worker.submit_command(self.nav_seq, WorkerCommand::SetScreencast(true));
                if !self.sync_stale_viewport_immediately(cx) {
                    self.pending_wake_capture = true;
                }
            }
        }
        cx.notify();
    }

    pub(super) fn flush_pending_wake_capture(&mut self, _cx: &mut Context<Self>) {
        if std::mem::take(&mut self.pending_wake_capture)
            && self.visible
            && !self.frozen
            && !self.standby
            && let Some(worker) = &self.worker
        {
            worker.submit_command(self.nav_seq, WorkerCommand::CaptureFrame);
        }
    }

    fn sync_stale_viewport_immediately(&mut self, _cx: &mut Context<Self>) -> bool {
        let Some(worker) = &self.worker else {
            return false;
        };
        let vp = self.effective_viewport();
        let vp_stale = (self.viewport == DeviceViewport::Desktop
            && self.measured_container_px().is_some()
            && super::viewport_hygiene::desktop_viewport_needs_sync(
                self.last_synced_desktop_vp,
                (vp.css_width, vp.css_height),
            ))
            || (self.last_synced_display_scale - vp.display_scale).abs() > 0.01;
        if !vp_stale {
            return false;
        }
        self.resize_task = None;
        self.resize_trailing_pending = false;
        self.pending_wake_capture = false;
        self.last_synced_desktop_vp =
            (self.viewport == DeviceViewport::Desktop).then_some((vp.css_width, vp.css_height));
        self.last_synced_display_scale = vp.display_scale;
        worker.submit_command(self.nav_seq, WorkerCommand::SetViewport(vp));
        true
    }

    pub(crate) fn set_muted(&mut self, muted: bool, cx: &mut Context<Self>) {
        if self.muted == muted {
            return;
        }
        self.muted = muted;
        if muted {
            self.audible = false;
        }
        if let Some(worker) = &self.worker {
            worker.submit_command(self.nav_seq, WorkerCommand::SetMuted(muted));
        }
        self.sync_tab_meta(cx);
        cx.notify();
    }

    pub(super) fn replace_surface(&mut self, next: EngineSurface, cx: &mut Context<Self>) {
        if let EngineSurface::Live(old) = std::mem::replace(&mut self.surface, next)
            && !self
                .last_live_frame
                .as_ref()
                .is_some_and(|f| std::sync::Arc::ptr_eq(&f.image, &old.image))
        {
            crate::editor::image_tab::drop_render_image(old.image, cx);
        }
    }

    pub(super) fn set_last_live_frame(&mut self, next: Option<LiveFrame>, cx: &mut Context<Self>) {
        if let Some(old) = std::mem::replace(&mut self.last_live_frame, next)
            && !matches!(
                &self.surface,
                EngineSurface::Live(cur) if std::sync::Arc::ptr_eq(&cur.image, &old.image)
            )
        {
            crate::editor::image_tab::drop_render_image(old.image, cx);
        }
    }

    pub fn tab_title(&self) -> Option<String> {
        match &self.surface {
            EngineSurface::Live(frame) if frame.is_error_page => {
                // P3-6: prefer Chromium's error heading (`h1`), never a bare hostname or URL.
                let t = frame.title.trim();
                let host = super::omnibox::format_display_url(&frame.url, false);
                let is_bare_host =
                    !t.contains(' ') && (t.eq_ignore_ascii_case(&host) || t.contains('.'));
                if !t.is_empty()
                    && !is_bare_host
                    && !t.starts_with("chrome-error://")
                    && !t.eq_ignore_ascii_case(frame.url.trim())
                    && !t.contains("://")
                {
                    Some(t.to_owned())
                } else {
                    Some("This site can't be reached".to_owned())
                }
            }
            EngineSurface::Live(frame) => {
                let t = frame.title.trim();
                if !t.is_empty() {
                    Some(t.to_owned())
                } else {
                    let host = super::omnibox::format_display_url(&frame.url, false);
                    (!host.is_empty()).then_some(host)
                }
            }
            EngineSurface::Error(err) => Some(err.heading.clone()),
            EngineSurface::BlankPage => self
                .current_url
                .as_deref()
                .map(|u| super::omnibox::format_display_url(u, false))
                .filter(|h| !h.is_empty()),
            EngineSurface::Idle => None,
        }
    }

    pub(super) fn notify_tab_unloaded(&self, cx: &mut Context<Self>) {
        if let Some(tab_id) = self.browser_tab_id {
            self.state
                .update(cx, |s, cx| s.mark_browser_tab_unloaded(tab_id, cx));
        }
    }

    pub(super) fn tab_key(&self) -> String {
        self.browser_tab_id
            .map_or_else(|| "browser-0".to_owned(), |id| format!("browser-{id}"))
    }

    pub(super) fn settle_nav_aborted(&mut self, nav_id: u64, canceled: bool, cx: &Context<Self>) {
        let history = self.state.read(cx).runtime.browsing_history();
        let comp = sage_browser::NavigationCompletion {
            success: false,
            web_error: if canceled {
                sage_browser::WEB_ERROR_OPERATION_CANCELED
            } else {
                sage_browser::WEB_ERROR_UNKNOWN
            },
            source: None,
        };
        let _ = self.nav.settle(&self.tab_key(), nav_id, comp, &history);
        self.nav.loading = false;
    }

    fn sync_url_display(&mut self, url: &str, cx: &Context<Self>) {
        if !self.url_focused && !self.url_dirty {
            let show_full = self.state.read(cx).browser_prefs.show_full_url;
            self.pending_url_sync = Some(super::omnibox::format_display_url(url, show_full));
        }
    }

    pub(super) fn flush_pending_history_title(&mut self, cx: &Context<Self>) {
        if !self.mode.is_artifact_sandbox() && self.nav.has_pending_title() {
            let history = self.state.read(cx).runtime.browsing_history();
            self.nav.flush_pending_title(&self.tab_key(), &history);
        }
    }

    fn schedule_pending_history_title_flush(&mut self, cx: &mut Context<Self>) {
        if !self.nav.has_pending_title() || self.history_flush_task.is_some() {
            return;
        }
        self.history_flush_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(2))
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.history_flush_task = None;
                pane.flush_pending_history_title(cx);
            });
        }));
    }

    pub(super) fn apply_nav_meta(
        &mut self,
        (title, url, back, fwd, is_error): (String, String, bool, bool, bool),
        cx: &mut Context<Self>,
    ) {
        (self.can_go_back, self.can_go_forward) = (back, fwd);
        let patch = |live: &mut LiveFrame| {
            if !title.trim().is_empty() || is_error || url != live.url {
                live.title.clone_from(&title);
            }
            live.url.clone_from(&url);
            (live.can_go_back, live.can_go_forward, live.is_error_page) = (back, fwd, is_error);
        };
        if let EngineSurface::Live(ref mut live) = self.surface {
            patch(live);
        }
        if let Some(ref mut prev) = self.last_live_frame {
            patch(prev);
        }
        if !url.is_empty() && !is_error {
            self.current_url = Some(url.clone());
            self.sync_url_display(&url, cx);
            if !self.mode.is_artifact_sandbox()
                && !title.trim().is_empty()
                && let Some(clean) = super::omnibox_rules::sanitize_history_url(&url)
            {
                let history = self.state.read(cx).runtime.browsing_history();
                self.nav
                    .set_document_title(&self.tab_key(), &clean, &title, &history);
                self.schedule_pending_history_title_flush(cx);
            }
        }
        self.sync_tab_meta(cx);
    }

    /// Handles a navigation that Chromium turned into a download (`KK8`, `KK9`): cancels the
    /// pending history entry, keeps the committed page and title, and restores the address bar.
    pub(super) fn apply_download_nav_cancelled(&mut self, seq: u64, cx: &mut Context<Self>) {
        let nav_id = self.nav.navigation_id.unwrap_or(seq);
        self.pending_preview_focus = false;
        self.url_dirty = false;
        self.settle_nav_aborted(nav_id, true, cx);
        if let Some(prev) = self.last_live_frame.clone() {
            self.current_url = Some(prev.url.clone());
            self.can_go_back = prev.can_go_back;
            self.can_go_forward = prev.can_go_forward;
            self.sync_url_display(&prev.url, cx);
            self.replace_surface(EngineSurface::Live(prev), cx);
        } else {
            self.current_url = None;
            if !self.url_focused {
                self.pending_url_sync = Some(String::new());
            }
            self.replace_surface(EngineSurface::Idle, cx);
        }
        self.sync_tab_meta(cx);
    }

    pub(super) fn apply_live_frame(&mut self, mut frame: LiveFrame, cx: &mut Context<Self>) {
        if let Some(prev) = &self.last_live_frame {
            // W50-P2-2: a top-frame navigation generation bump is always a document change even
            // when the destination runs `history.replaceState` / `#hash` before the next frame.
            let real_nav = prev.nav_gen != frame.nav_gen
                || (!frame.same_document && !frame.url.is_empty() && prev.url != frame.url);
            if real_nav {
                self.exit_comment_mode(cx);
            }
        }
        // T4/KK11: preserve the previous title while navigating if the new document has not set one yet.
        if frame.title.trim().is_empty()
            && !frame.is_error_page
            && let Some(prev) = &self.last_live_frame
            && !prev.title.trim().is_empty()
            && prev.url == frame.url
        {
            frame.title = prev.title.clone();
        }
        if !frame.url.is_empty() && frame.url != "about:blank" {
            self.current_url = Some(frame.url.clone());
            self.sync_url_display(&frame.url, cx);
            if !self.mode.is_artifact_sandbox()
                && !frame.is_error_page
                && let Some(clean_url) = super::omnibox_rules::sanitize_history_url(&frame.url)
            {
                let tab_key = self.tab_key();
                let history = self.state.read(cx).runtime.browsing_history();
                if self.nav.loading {
                    let id = self.nav.navigation_id.unwrap_or(self.nav_seq);
                    self.nav.finish(&tab_key, id, Some(&clean_url), &history);
                } else if self.nav.committed_url.is_none() {
                    let id = self.nav.navigation_id.map_or(1, |n| n.saturating_add(1));
                    self.nav.start(id);
                    self.nav.finish(&tab_key, id, Some(&clean_url), &history);
                } else if self.nav.committed_url.as_deref() != Some(clean_url.as_str()) {
                    self.nav.source_changed_with_kind(
                        &tab_key,
                        &clean_url,
                        frame.same_document,
                        &history,
                    );
                }
                if !frame.title.trim().is_empty() {
                    self.nav
                        .set_document_title(&tab_key, &clean_url, &frame.title, &history);
                    self.schedule_pending_history_title_flush(cx);
                }
            }
        }
        // W8 (P2-6): Chromium's native navigation history is the sole live Back/Forward source.
        (self.can_go_back, self.can_go_forward, self.nav.loading) =
            (frame.can_go_back, frame.can_go_forward, false);
        self.set_last_live_frame(Some(frame.clone()), cx);
        self.replace_surface(EngineSurface::Live(frame), cx);
        self.probe_autofill_for_current_origin(cx);
        self.sync_tab_meta(cx);
        if self.find_open {
            self.run_find_in_page(cx);
        }
    }

    pub fn preview_thumbnail(&self) -> Option<std::sync::Arc<gpui::RenderImage>> {
        match &self.surface {
            EngineSurface::Live(f) => Some(std::sync::Arc::clone(&f.image)),
            _ => self
                .last_live_frame
                .as_ref()
                .map(|f| std::sync::Arc::clone(&f.image)),
        }
    }

    pub(super) fn apply_popup_and_new_tabs(
        &self,
        adopted_popups: Vec<super::target_handle::AdoptedPopupHandle>,
        new_tab_urls: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let opener_tab_id = self.browser_tab_id;
        let opener_pid = opener_tab_id.and_then(|tid| {
            self.state
                .read(cx)
                .browser_tab_meta(tid)
                .and_then(|m| m.project_id.clone())
        });
        for handle in adopted_popups {
            self.state.update(cx, |s, cx| {
                s.open_popup_browser_tab_after(opener_tab_id, opener_pid.clone(), handle, cx)
            });
        }
        for url in new_tab_urls {
            self.state.update(cx, |s, cx| {
                s.open_browser_tab_after(opener_tab_id, opener_pid.clone(), Some(url), cx)
            });
        }
    }

    pub(super) fn sync_tab_meta(&self, cx: &mut Context<Self>) {
        let Some(tab_id) = self.browser_tab_id else {
            return;
        };
        let patch = crate::state::BrowserTabMetaPatch {
            url: self.current_url.clone(),
            title: self.tab_title(),
            audible: Some(self.audible),
            muted: Some(self.muted),
            loading: Some(self.nav.loading),
            lifecycle_state: None,
        };
        self.state.update(cx, |s, cx| {
            s.apply_browser_tab_patch(tab_id, patch, cx);
        });
    }
}
