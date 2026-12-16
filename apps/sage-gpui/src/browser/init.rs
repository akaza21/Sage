//! Construction and GPUI subscription wiring for `BrowserPane` (`R08–R11`).

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{AppContext as _, Context, Entity, Window};
use gpui_component::input::{InputEvent, InputState};

use crate::state::WorkbenchState;

use super::viewport_hygiene::{ArtifactSandboxConfig, BrowserPaneMode};
use super::warm_start::{DeviceViewport, EngineSurface};
use super::{BROWSER_URL_PLACEHOLDER, BrowserPane, ntp, omnibox};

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
        Self::new_with_mode(
            state,
            BrowserPaneMode::ArtifactSandbox(ArtifactSandboxConfig {
                allowed_url,
                auth_token,
            }),
            None,
            window,
            cx,
        )
    }

    fn new_with_mode(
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
            let (worker, exec) = (this.worker.take(), cx.background_executor().clone());
            async move {
                if let Some(w) = worker {
                    let _ = exec
                        .spawn(async move { w.shutdown_and_wait(Duration::from_millis(800)) })
                        .await;
                }
            }
        });
        let (project_id, last_dark_mode, last_show_full_url) = {
            let s = state.read(cx);
            (
                s.active_project.as_ref().map(|p| p.id.clone()),
                s.palette().is_dark,
                s.browser_prefs.show_full_url,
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
            viewport: DeviceViewport::Desktop,
            rotated: false,
            zoom_pct: 100,
            annotate_active: false,
            menu_open: false,
            find_open: false,
            find_matches: None,
            device_toolbar_open: false,
            can_go_back: false,
            can_go_forward: false,
            pinned_apps: Vec::new(),
            pinned_project_id: project_id.clone(),
            pin_form_open: false,
            confirm_delete_pin_id: None,
            current_url: None,
            surface: EngineSurface::Idle,
            last_live_frame: None,
            last_inspected: None,
            worker: None,
            worker_seq: 0,
            frame_bounds: Rc::new(Cell::new(None)),
            surface_bounds: Rc::new(Cell::new(None)),
            measured_layout: Rc::new(Cell::new(None)),
            display_scale: scale,
            last_synced_desktop_vp: None,
            last_synced_display_scale: scale,
            last_dark_mode,
            pending_url_sync: None,
            pending_clear_pin_inputs: false,
            nav_seq: 0,
            find_seq: 0,
            worker_task: None,
            resize_task: None,
            find_task: None,
            pin_task: None,
            standby: false,
            autofill_open: false,
            autofill_loading: false,
            autofill_started_at: None,
            autofill_items: Vec::new(),
            autofill_error: None,
            autofill_url: None,
            autofill_task: None,
            autofill_delay_task: None,
            pane_focus: cx.focus_handle(),
            preview_focus: cx.focus_handle(),
            pending_preview_focus: false,
            ime_marked_text: None,
            last_click_pos: None,
            nav: sage_browser::TabNavigation::new(false),
            visible: true,
            frozen: false,
            audible: false,
            muted: false,
            url_focused: false,
            pending_url_select_all: false,
            url_mouse_down_pos: None,
            programmatic_url_value: None,
            omnibox: omnibox::OmniboxState::default(),
            ntp: ntp::NtpState::new(mode.is_artifact_sandbox()),
            last_show_full_url,
            mode,
            browser_tab_id,
            _subscriptions: vec![
                url_sub,
                ntp_sub,
                find_sub,
                pin_url_sub,
                state_sub,
                release_sub,
                quit_sub,
            ],
        };
        if !pane.mode.is_artifact_sandbox() {
            pane.refresh_pinned_apps_async(project_id, cx);
            pane.refresh_ntp_dev_servers(false, cx);
        }
        pane
    }
}
