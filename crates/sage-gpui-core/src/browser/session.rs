//! Browser session worker lifecycle, warm-start standby management, and frame application.

use gpui::Context;

use super::worker::{
    SessionWorker, StartMode, ViewportSpec, WorkerBatch, WorkerCommand, WorkerLaunch,
};
use super::{BrowserPane, DeviceViewport, EngineSurface};
use crate::ui::toast;

impl BrowserPane {
    /// Opt-in warm-start hook: launches headless Chromium lazily on explicit user intent
    /// (focusing the URL bar or typing on NTP). All subsequent sleep/unload transitions are
    /// owned solely by `BrowserTabLifecycle` (`W7`/`P2-5`).
    pub fn warm_start(&mut self, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox()
            || !self.visible
            || self.worker.is_some()
            || !matches!(self.surface, EngineSurface::Idle)
        {
            return;
        }
        self.start_worker(
            self.nav_seq,
            StartMode::WarmStandby,
            self.effective_viewport(),
            cx,
        );
    }

    pub fn attach_adopted_popup(
        &mut self,
        handle: super::target_handle::AdoptedPopupHandle,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let seq = self.bump_nav_seq();
        if let Some(url) = handle.initial_url() {
            let full = self.state.read(cx).browser_prefs.show_full_url;
            self.set_url_input_value(super::omnibox::format_display_url(&url, full), window, cx);
            self.current_url = Some(url);
        }
        self.nav.start(seq);
        self.replace_surface(EngineSurface::BlankPage, cx);
        self.start_worker(
            seq,
            StartMode::AdoptPopup(handle),
            self.effective_viewport(),
            cx,
        );
        self.sync_tab_meta(cx);
        cx.notify();
    }

    pub(super) fn start_worker(
        &mut self,
        seq: u64,
        mode: StartMode,
        viewport: ViewportSpec,
        cx: &mut Context<Self>,
    ) {
        let is_standby = matches!(mode, StartMode::WarmStandby);
        self.standby = is_standby;
        if let Some(old) = self.worker.take() {
            old.shutdown();
        }
        self.worker_task = None;
        self.clear_resize_state();
        self.worker_seq = self.worker_seq.wrapping_add(1);
        let worker_id = self.worker_seq;
        let iso = self
            .browser_tab_id
            .map(super::warm_start::get_tab_isolation)
            .unwrap_or_default();
        let effective_host = [iso.host_id, self.ntp.host_id]
            .into_iter()
            .find(|h| h.is_remote())
            .unwrap_or_else(|| self.state.read(cx).active_host_id());
        if let sage_host_protocol::id::HostId::Remote(iid) = effective_host {
            let live_port = self.state.read(cx).runtime.current_socks_proxy_port(iid);
            let stored_valid = iso
                .proxy_socks5_port
                .filter(|&p| p > 0 && live_port == Some(p));
            if stored_valid.is_none() {
                if let Some(tid) = self.browser_tab_id {
                    super::warm_start::set_tab_remote_proxy(tid, Some(iid.to_string()), None);
                }
                let (runtime, tab_id) = (self.state.read(cx).runtime.clone(), self.browser_tab_id);
                self.worker_task = Some(cx.spawn(async move |this, cx| {
                    let res = runtime.open_socks_proxy_for_host(iid).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.worker_seq != worker_id || this.nav_seq != seq {
                            return;
                        }
                        this.worker_task = None;
                        let msg = match res {
                            Ok(port) if port > 0 => {
                                if let Some(tid) = tab_id {
                                    super::warm_start::set_tab_remote_proxy(
                                        tid,
                                        Some(iid.to_string()),
                                        Some(port),
                                    );
                                }
                                return this.spawn_worker_now(
                                    seq,
                                    mode,
                                    viewport,
                                    (effective_host, Some(port)),
                                    cx,
                                );
                            }
                            Ok(_) => "Remote browser proxy returned an invalid port.".into(),
                            Err(err) => format!("Remote browser proxy unavailable: {err}"),
                        };
                        this.fail_worker_launch(is_standby, seq, msg, cx);
                    });
                }));
                return;
            }
        }
        self.spawn_worker_now(
            seq,
            mode,
            viewport,
            (effective_host, iso.proxy_socks5_port),
            cx,
        );
    }

    fn abort_nav_to(&mut self, seq: u64, next: EngineSurface, cx: &mut Context<Self>) {
        let nid = self.nav.navigation_id.unwrap_or(seq);
        self.pending_preview_focus = false;
        self.settle_nav_aborted(nid, false, cx);
        self.replace_surface(next, cx);
        self.sync_tab_meta(cx);
    }

    fn fail_worker_launch(
        &mut self,
        is_standby: bool,
        seq: u64,
        msg: String,
        cx: &mut Context<Self>,
    ) {
        self.standby = false;
        if self.nav.loading || matches!(self.surface, EngineSurface::BlankPage) {
            let nid = self.nav.navigation_id.unwrap_or(seq);
            self.settle_nav_aborted(nid, false, cx);
        }
        self.notify_tab_unloaded(cx);
        if !is_standby {
            let next = self
                .last_live_frame
                .clone()
                .map_or(EngineSurface::Idle, EngineSurface::Live);
            self.replace_surface(next, cx);
            self.sync_tab_meta(cx);
            toast(&self.state, msg, true, cx);
        }
        cx.notify();
    }

    fn spawn_worker_now(
        &mut self,
        seq: u64,
        mode: StartMode,
        viewport: ViewportSpec,
        host_proxy: (sage_host_protocol::id::HostId, Option<u16>),
        cx: &mut Context<Self>,
    ) {
        let (worker_id, is_standby) = (self.worker_seq, matches!(mode, StartMode::WarmStandby));
        self.last_dark_mode = self.state.read(cx).palette().is_dark;
        self.last_synced_desktop_vp = (self.viewport == DeviceViewport::Desktop)
            .then_some((viewport.css_width, viewport.css_height));
        self.last_synced_display_scale = viewport.display_scale;
        let persistent_profile_dir = match (!self.mode.is_artifact_sandbox())
            .then(|| {
                let rt = &self.state.read(cx).runtime;
                let remote = host_proxy.0.instance_id().map(|id| id.to_string());
                super::profile::host_browser_profile_dir(rt.profile_dir(), remote.as_deref())
            })
            .transpose()
        {
            Ok(dir) => dir,
            Err(err) => return self.fail_worker_launch(is_standby, seq, err.public_message(), cx),
        };
        let launch = WorkerLaunch {
            id: worker_id,
            seq,
            mode,
            viewport,
            dark_mode: self.last_dark_mode,
            visible: self.visible && !is_standby,
            sandbox: self.mode.sandbox_config().cloned(),
            persistent_profile_dir,
            proxy_socks5_port: host_proxy.1,
            svg: cx.svg_renderer(),
            capture_count: std::sync::Arc::clone(&self.capture_count),
        };
        let (worker, rx) = match SessionWorker::spawn(launch) {
            Ok(pair) => pair,
            Err(err) => return self.fail_worker_launch(is_standby, seq, err, cx),
        };
        if self.console.open && !is_standby {
            worker.submit_command(seq, WorkerCommand::SetConsoleSubscribed(true));
        }
        self.worker = Some(worker);
        self.worker_task = Some(cx.spawn(async move |this, cx| {
            while let Some(batch) = rx.recv().await {
                if this
                    .update(cx, |this, cx| this.apply_worker_batch(worker_id, batch, cx))
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| this.handle_worker_closed(worker_id, cx));
        }));
    }

    fn apply_worker_batch(&mut self, worker_id: u64, batch: WorkerBatch, cx: &mut Context<Self>) {
        if self.worker.as_ref().map(SessionWorker::id) != Some(worker_id) {
            return;
        }
        if batch.ephemeral_profile_warning {
            let notice = super::profile::PROFILE_LOCK_FALLBACK_TOAST;
            toast(&self.state, notice, false, cx);
        }
        if let Some(dialog) = batch.page_dialog {
            self.page_dialog = dialog;
        }
        self.show_page_picker(batch.page_picker);
        self.open_file_chooser(batch.file_chooser, cx);
        if let Some(audible) = batch.audible
            && self.audible != (audible && !self.muted)
        {
            self.audible = audible && !self.muted;
            self.sync_tab_meta(cx);
        }
        if let Some((seq, msg, transport_dead, is_navigation)) = batch.error {
            let safe_msg = super::preview_fallback::sanitize_browser_toast_error(&msg);
            if transport_dead {
                self.teardown_session(cx);
                toast(&self.state, safe_msg, true, cx);
                cx.notify();
                return;
            }
            if self.nav_seq == seq {
                if is_navigation
                    && (self.nav.loading
                        || self.is_opening()
                        || matches!(self.surface, EngineSurface::BlankPage))
                {
                    let next = self
                        .last_live_frame
                        .clone()
                        .map_or(EngineSurface::Idle, EngineSurface::Live);
                    self.abort_nav_to(seq, next, cx);
                }
                toast(&self.state, safe_msg, true, cx);
            }
        }
        if let Some(seq) = batch.download_nav
            && self.nav_seq == seq
        {
            self.apply_download_nav_cancelled(seq, cx);
        }
        if let Some((seq, err)) = batch.nav_error
            && self.nav_seq == seq
        {
            self.abort_nav_to(seq, EngineSurface::Error(err), cx);
        }
        if let Some((seq, frame)) = batch.frame {
            if self.nav_seq == seq {
                self.apply_live_frame(frame, cx);
            } else if seq == 0
                && matches!(
                    self.surface,
                    EngineSurface::Live(_)
                        | EngineSurface::Snapshot(_)
                        | EngineSurface::FrozenEvicted
                )
            {
                // W54-P2-1: title-only changes travel through `batch.nav_meta` in place; never
                // run `apply_live_frame` (history writes + Find re-runs) on title ticks.
                let meta_changed = self
                    .last_live_frame
                    .as_ref()
                    .is_none_or(|p| p.url != frame.url || p.nav_gen != frame.nav_gen);
                if meta_changed && !self.is_opening() {
                    self.apply_live_frame(frame, cx);
                } else {
                    let title_changed = self
                        .last_live_frame
                        .as_ref()
                        .is_some_and(|p| p.title != frame.title);
                    self.set_last_live_frame(Some(frame.clone()), cx);
                    self.replace_surface(EngineSurface::Live(frame), cx);
                    if title_changed {
                        self.sync_tab_meta(cx);
                    }
                }
            }
        }
        if let Some(loading) = batch.main_frame_loading.filter(|_| !self.is_opening())
            && self.nav.loading != loading
        {
            self.nav.loading = loading;
            self.sync_tab_meta(cx);
        }
        if let Some(meta) = batch.nav_meta {
            self.apply_nav_meta(meta, cx);
        }
        if let Some((origin, png)) = batch.favicon {
            self.apply_captured_favicon(&origin, &png, cx);
        }
        if let Some((seq, res)) = batch.find
            && self.find_seq == seq
            && self.find_open
        {
            self.find_matches = Some(res);
            self.find_in_flight = false;
            let pending = std::mem::take(&mut self.find_pending_step);
            if pending != 0 {
                self.step_find_in_page(pending, cx);
            }
        }
        if let Some(hover) = batch.comment_hover {
            self.annotation.hover_css_rect = hover;
        }
        if let Some((seq, outcome)) = batch.comment_pick
            && self.nav_seq == seq
        {
            self.on_comment_pick_ready(outcome, cx);
        }
        for (level, text) in batch.console_events {
            self.console.push_event(&level, &text);
        }
        if let Some(menu) = batch.nav_history {
            self.nav_history_menu = Some(menu);
        }
        if let Some((local_pos, hit)) = batch.page_context_hit {
            self.page_context_menu =
                Some(super::context_menu::PageContextMenuState { local_pos, hit });
        }
        for (intent, text) in batch.sandbox_selections {
            self.apply_sandbox_selection(intent, text, cx);
        }
        self.apply_sandbox_bridge_messages(batch.sandbox_bridge_msgs, cx);
        if !batch.adopted_popups.is_empty() || !batch.new_tab_urls.is_empty() {
            self.apply_popup_and_new_tabs(batch.adopted_popups, batch.new_tab_urls, cx);
        }
        if batch.page_closed_tab
            && let Some(tab_id) = self.browser_tab_id
        {
            self.teardown_session(cx);
            self.state.update(cx, |s, cx| {
                s.close_right_pane_tab(crate::state::RightPaneLens::Browser(tab_id), cx);
            });
            return;
        }
        if batch.closed {
            self.handle_worker_closed(worker_id, cx);
        }
        let _ = batch.downloads_rev;
        cx.notify();
    }

    fn reset_worker_runtime_state(&mut self, cx: &mut Context<Self>) {
        self.worker_task = None;
        self.page_dialog = None;
        (self.standby, self.can_go_back, self.can_go_forward) = (false, false, false);
        (self.audible, self.pending_preview_focus, self.nav.loading) = (false, false, false);
        self.set_last_live_frame(None, cx);
    }

    pub(super) fn teardown_session(&mut self, cx: &mut Context<Self>) -> bool {
        self.flush_pending_history_title(cx);
        self.bump_nav_seq();
        self.find_seq = self.find_seq.wrapping_add(1);
        self.clear_resize_state();
        self.history_flush_task = None;
        self.find_task = None;
        self.last_synced_desktop_vp = None;
        self.find_matches = None;
        self.exit_comment_mode(cx);
        self.reset_worker_runtime_state(cx);
        self.replace_surface(EngineSurface::Idle, cx);
        let had = self.worker.take().inspect(|w| w.shutdown()).is_some();
        self.sync_tab_meta(cx);
        self.notify_tab_unloaded(cx);
        had
    }

    fn handle_worker_closed(&mut self, worker_id: u64, cx: &mut Context<Self>) {
        if self.worker.as_ref().map(SessionWorker::id) != Some(worker_id) {
            return;
        }
        self.worker = None;
        self.reset_worker_runtime_state(cx);
        if matches!(
            self.surface,
            EngineSurface::Live(_)
                | EngineSurface::BlankPage
                | EngineSurface::Snapshot(_)
                | EngineSurface::FrozenEvicted
        ) {
            self.replace_surface(EngineSurface::Idle, cx);
        }
        self.sync_tab_meta(cx);
        self.notify_tab_unloaded(cx);
        cx.notify();
    }
}
