//! Construction and GPUI subscription wiring for `BrowserPane` (`R08–R11`).

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{AppContext as _, Context, Entity, Window};
use gpui_component::input::{InputEvent, InputState};

use crate::native_dialog::{
    ALL_FILES_SAVE_FILTER, extract_win32_hwnd, prompt_save_path_with_filter,
};
use crate::state::WorkbenchState;

use super::downloads::{
    downloads_revision, has_active_downloads, has_pending_download_side_effects,
    take_download_toasts,
};
use super::downloads_actions::{
    cancel_download, claim_next_save_as_prompt, finish_save_as_dialog, resolve_save_as_initial_dir,
};
use super::downloads_ops::complete_save_as_download;
use super::viewport_hygiene::{ArtifactSandboxConfig, BrowserPaneMode};
use super::warm_start::{DeviceViewport, EngineSurface};
use super::{BROWSER_URL_PLACEHOLDER, BrowserPane, ntp, omnibox};
use crate::ui::toast;

impl BrowserPane {
    pub fn new_for_tab(
        state: Entity<WorkbenchState>,
        tab_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_mode(state, BrowserPaneMode::Standard, Some(tab_id), window, cx)
    }

    /// Creates a locked-down preview pane for a single sandboxed HTML artifact:
    /// autofill, saved passwords, navigation, external links, and agent control are disabled.
    pub fn new_artifact_sandbox(
        state: Entity<WorkbenchState>,
        allowed_url: String,
        auth_token: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let cfg = ArtifactSandboxConfig::for_html(allowed_url, auth_token);
        Self::new_with_mode(
            state,
            BrowserPaneMode::ArtifactSandbox(cfg),
            None,
            window,
            cx,
        )
    }

    pub(super) fn new_with_mode(
        state: Entity<WorkbenchState>,
        mode: BrowserPaneMode,
        browser_tab_id: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mk_input = |ph: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(ph))
        };
        let url_input = mk_input(BROWSER_URL_PLACEHOLDER, window, cx);
        let ntp_input = mk_input(BROWSER_URL_PLACEHOLDER, window, cx);
        let find_input = mk_input("Find in page…", window, cx);
        let pin_title_input = mk_input("App title", window, cx);
        let pin_url_input = mk_input("https://example.com", window, cx);
        let prompt_input = mk_input("", window, cx);

        let url_sub = cx.subscribe_in(
            &url_input,
            window,
            |this, _, event: &InputEvent, window, cx| this.on_url_input_event(event, window, cx),
        );
        let ntp_sub = cx.subscribe_in(
            &ntp_input,
            window,
            |this, _, event: &InputEvent, window, cx| this.on_ntp_input_event(event, window, cx),
        );
        let find_sub = cx.subscribe_in(
            &find_input,
            window,
            |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::Change => this.run_find_in_page(cx),
                InputEvent::PressEnter { secondary, shift } => {
                    this.step_find_in_page(if *secondary || *shift { -1 } else { 1 }, cx);
                }
                _ => {}
            },
        );
        let pin_url_sub = cx.subscribe_in(
            &pin_url_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit_pin_app(window, cx);
                }
            },
        );
        let prompt_sub = cx.subscribe(&prompt_input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.answer_page_dialog(true, cx);
            }
        });
        let state_sub = cx.observe(&state, |this, _, cx| {
            this.sync_pinned_apps(cx);
            this.sync_color_scheme(cx);
            cx.notify();
        });
        let release_sub = cx.on_release(|this, cx| this.cleanup_on_release(cx));
        let quit_sub = cx.on_app_quit(|this, cx| {
            this.state
                .read(cx)
                .runtime
                .passwords()
                .clear_clipboard_on_exit();
            this.clear_autofill_state();
            this.replace_surface(EngineSurface::Idle, cx);
            this.worker_task = None;
            this.downloads_watch_task = None;
            let (worker, exec) = (this.worker.take(), cx.background_executor().clone());
            async move {
                if let Some(w) = worker {
                    let _ = exec
                        .spawn(async move { w.shutdown_and_wait(Duration::from_millis(800)) })
                        .await;
                }
            }
        });
        let (project_id, last_dark_mode) = {
            let s = state.read(cx);
            (
                s.active_project.as_ref().map(|p| p.id.clone()),
                s.palette().is_dark,
            )
        };
        let scale = f64::from(window.scale_factor()).clamp(1.0, 4.0);
        let mut pane = Self {
            state,
            url_input,
            ntp_input,
            find_input,
            pin_title_input,
            pin_url_input,
            prompt_input,
            page_dialog: None,
            dialog_focus: cx.focus_handle(),
            page_picker: None,
            picker: super::page_picker::PickerView::new(window, cx),
            file_window: Default::default(),
            viewport: DeviceViewport::Desktop,
            rotated: false,
            zoom_pct: 100,
            comment_mode: false,
            comment_drag: None,
            annotation: super::comment::AnnotationState::default(),
            last_comment_hover: None,
            console: super::console_drawer::ConsoleDrawerState::default(),
            menu_open: false,
            downloads_open: false,
            nav_history_menu: None,
            page_context_menu: None,
            last_downloads_rev: 0,
            downloads_watch_task: None,
            find_open: false,
            find_matches: None,
            device_toolbar_open: false,
            can_go_back: false,
            can_go_forward: false,
            pinned_apps: Vec::new(),
            pinned_project_id: project_id.clone(),
            applied_pinned_rev: 0,
            pin_form_open: false,
            current_url: None,
            surface: EngineSurface::Idle,
            last_live_frame: None,
            worker: None,
            worker_seq: 0,
            frame_bounds: Rc::new(Cell::new(None)),
            surface_bounds: Rc::new(Cell::new(None)),
            measured_layout: Rc::new(Cell::new(None)),
            display_scale: scale,
            last_synced_desktop_vp: None,
            last_synced_display_scale: scale,
            capture_count: Default::default(),
            last_dark_mode,
            pending_url_sync: None,
            pending_clear_pin_inputs: false,
            nav_seq: 0,
            opening_seq: None,
            find_seq: 0,
            find_in_flight: false,
            find_pending_step: 0,
            worker_task: None,
            resize_task: None,
            resize_trailing_pending: false,
            pending_wake_capture: false,
            history_flush_task: None,
            find_task: None,
            pin_task: None,
            pin_refresh_task: None,
            snapshot_decode_task: None,
            standby: false,
            autofill_open: false,
            autofill_loading: false,
            autofill_delay: crate::loading::DelayedLoadTracker::default(),
            autofill_items: Vec::new(),
            autofill_error: None,
            autofill_url: None,
            autofill_task: None,
            autofill_has_saved: false,
            autofill_probe_origin: None,
            autofill_probe_task: None,
            pane_focus: cx.focus_handle(),
            site_info_focus: cx.focus_handle().tab_stop(true),
            preview_focus: cx.focus_handle(),
            menu_trigger_focus: cx.focus_handle().tab_stop(true),
            menu_focus: cx.focus_handle(),
            menu_opener: cx.focus_handle(),
            pending_preview_focus: false,
            pointer_selecting: false,
            pointer_presses: 0,
            last_pointer_css: None,
            last_pointer_move: None,
            hover_trailing: None,
            hover_flush_task: None,
            ime_marked_text: None,
            last_click_pos: None,
            nav: sage_browser::TabNavigation::new(false),
            visible: true,
            frozen: false,
            audible: false,
            muted: false,
            url_focused: false,
            url_dirty: false,
            programmatic_url_value: None,
            omnibox: omnibox::OmniboxState::default(),
            ntp: ntp::NtpState::new(mode.is_artifact_sandbox()),
            mode,
            sandbox_selection: None,
            sandbox_bridge: None,
            browser_tab_id,
            _subscriptions: vec![
                url_sub,
                ntp_sub,
                find_sub,
                pin_url_sub,
                prompt_sub,
                state_sub,
                release_sub,
                quit_sub,
            ],
        };
        if !pane.mode.is_artifact_sandbox() {
            pane.refresh_pinned_apps_async(
                project_id,
                sage_workbench_store::PinnedAppStore::current_rev(),
                cx,
            );
            pane.refresh_ntp_dev_servers(false, cx);
            let history = pane.state.read(cx).runtime.browsing_history();
            if super::downloads::bind_downloads_history(history.clone()) {
                cx.spawn(async move |this, cx| {
                    let rows = cx
                        .background_spawn(async move {
                            history
                                .list_downloads()
                                .unwrap_or_default()
                                .into_iter()
                                .map(|row| {
                                    let missing = !std::path::Path::new(&row.final_path).exists();
                                    (row, missing)
                                })
                                .collect::<Vec<_>>()
                        })
                        .await;
                    super::downloads::apply_hydrated_downloads(rows);
                    let _ = this.update(cx, |_, cx| cx.notify());
                })
                .detach();
            }
        }
        pane
    }

    fn should_watch_downloads(&self) -> bool {
        !self.standby
            && (self.downloads_open
                || has_active_downloads()
                || has_pending_download_side_effects())
    }

    pub(super) fn poll_downloads_side_effects(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.last_downloads_rev = downloads_revision();
        // P3-5: only run the 250 ms watch loop while a download is active, the popover is open,
        // or a side effect is pending (zero background polling on idle browsing tabs).
        let should_watch = self.should_watch_downloads();
        if should_watch && self.downloads_watch_task.is_none() {
            self.downloads_watch_task = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    let keep = this
                        .update(cx, |pane, cx| {
                            if !pane.should_watch_downloads() {
                                pane.downloads_watch_task = None;
                                return false;
                            }
                            let rev = downloads_revision();
                            if rev != pane.last_downloads_rev {
                                pane.last_downloads_rev = rev;
                                cx.notify();
                            }
                            true
                        })
                        .unwrap_or(false);
                    if !keep {
                        break;
                    }
                }
            }));
        } else if !should_watch {
            self.downloads_watch_task = None;
        }
        if !has_pending_download_side_effects() {
            return;
        }
        let toasts = take_download_toasts();
        if !toasts.is_empty() {
            self.state.update(cx, |s, cx| {
                for (msg, is_err) in toasts {
                    s.push_toast(msg, is_err);
                }
                cx.notify();
            });
        }
        // P1-1 & P3-6: zero filesystem I/O on render; resolve folder off-thread and reuse
        // `native_dialog::prompt_save_path_with_filter` with real owner HWND + full dialog guard.
        if let Some((id, file_name, configured_dir)) = claim_next_save_as_prompt() {
            let owner_hwnd = extract_win32_hwnd(window);
            cx.spawn(async move |this, cx| {
                let initial_dir = cx
                    .background_spawn(async move {
                        resolve_save_as_initial_dir(configured_dir.as_deref())
                    })
                    .await;
                let filter = ALL_FILES_SAVE_FILTER;
                let picked =
                    prompt_save_path_with_filter(owner_hwnd, initial_dir, file_name, filter, cx)
                        .await;
                finish_save_as_dialog();
                let _ = this.update(cx, |pane, cx| {
                    match picked {
                        Some(path) => {
                            if let Err(err) = complete_save_as_download(id, &path) {
                                toast(&pane.state, err.public_message(), true, cx);
                            }
                        }
                        None => {
                            cancel_download(id);
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(super) fn sync_render_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_live()
            || self
                .autofill_url
                .as_deref()
                .is_some_and(|url| self.current_url.as_deref() != Some(url))
        {
            self.clear_autofill_state();
        }
        if let Some(url) = self.pending_url_sync.take() {
            self.set_url_input_value(url, window, cx);
        }
        if !self.url_focused && !self.url_dirty && window.is_window_active() {
            self.sync_unfocused_url_display(window, cx);
        }
        if self.ntp.needs_autofocus
            && self.current_url.is_none()
            && matches!(self.surface, super::EngineSurface::Idle)
        {
            self.ntp.needs_autofocus = false;
            self.ntp_input.update(cx, |inp, cx| inp.focus(window, cx));
        }
        if self.pending_preview_focus && matches!(self.surface, super::EngineSurface::Live(_)) {
            self.pending_preview_focus = false;
            if self.pane_focus.is_focused(window) {
                window.focus(&self.preview_focus, cx);
            }
        }
        self.sync_page_dialog(window, cx);
        self.sync_picker_calendar(window, cx);
        if self.pending_clear_pin_inputs {
            self.pending_clear_pin_inputs = false;
            self.pin_title_input
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.pin_url_input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
    }
}
