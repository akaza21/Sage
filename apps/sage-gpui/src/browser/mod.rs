//! Lazy opt-in headless Chromium/Edge CDP Live Browser & Pinned Web Apps panel (`R08–R11`).

mod actions;
mod autofill;
mod cdp_input;
mod cdp_pipe;
mod cdp_wire;
mod chromium;
mod chromium_launch;
mod dom_scripts;
mod fetch;
pub mod keys;
pub mod lifecycle;
mod media_guard;
mod menu;
mod ntp;
mod omnibox;
mod omnibox_rules;
mod pin_actions;
mod pinned;
mod preview;
mod preview_fallback;
mod profile;
mod session;
mod shared_host;
mod toolbar;
pub mod viewport_hygiene;
mod warm_start;
mod worker;

pub use cdp_wire::extract_top_level_cdp_id;
pub use chromium_launch::{build_chromium_launch_args, build_chromium_launch_args_for_mode};
pub use fetch::{
    COMMON_DEV_PORTS, DEV_PROBE_CACHE_TTL, MAX_URL_BYTES, cached_dev_servers_snapshot,
    cached_local_dev_servers, detect_local_dev_servers, validate_and_normalize_url,
};
pub use keys::{
    BROWSER_PAGE_KEY_CONTEXT, BROWSER_TAB_KEY_CONTEXT, BrowserChord, BrowserCloseTab,
    BrowserFindInPage, BrowserFocusAddressBar, BrowserNewTab, reserved_browser_chord,
};
pub use lifecycle::{
    AwakeReason, BrowserLifecyclePolicy, BrowserTabLifecycle, BrowserTabState, LifecycleAction,
    MAX_BROWSER_TABS_PER_PROJECT,
};
pub(crate) use ntp::render_browser_tab_icon;
pub use ntp::{MAX_NTP_RECENT_ORIGINS, RecentOriginEntry, load_recent_origins};
pub use omnibox::{
    MAX_OMNIBOX_SUGGESTIONS, OmniboxDecision, OmniboxSuggestion, UrlSecurityKind,
    format_display_url, looks_like_url, query_history_suggestions, resolve_omnibox_input,
    sanitize_history_url, search_url, url_security_kind,
};
pub use profile::{
    LEGACY_PROFILE_RESET_TOAST, PROFILE_LOCK_FALLBACK_TOAST, PreparedProfile,
    cleanup_legacy_sibling_browser_profile, cleanup_legacy_sibling_browser_profile_checked,
    prepare_browser_profile,
};
pub use shared_host::{shared_host_is_alive, shared_host_memory_bytes, should_close_popup_target};
pub use viewport_hygiene::{
    ARTIFACT_SANDBOX_GUARD_JS, ArtifactSandboxConfig, BrowserPaneMode, classify_window_open_event,
    compute_browser_viewport, desktop_viewport_needs_sync, emulated_color_scheme_params,
    is_sandbox_request_allowed, prefers_color_scheme_value, sandbox_fetch_command,
    sanitize_url_for_persistence, sanitize_url_for_prompt,
};

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AppContext as _, Bounds, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement, Pixels, Render, Styled, Subscription, Task, Window, prelude::FluentBuilder as _,
};
use gpui_component::{
    input::{InputEvent, InputState},
    v_flex,
};
use sage_workbench_store::PinnedAppRecord;

use crate::runtime::OriginCredential;
use crate::state::WorkbenchState;
use cdp_input::LiveFrame;
use warm_start::{DeviceViewport, EngineSurface};
use worker::SessionWorker;

pub const BROWSER_URL_PLACEHOLDER: &str = "Search or enter URL";

/// Cross-platform Live Browser Preview & Pinned Web Apps pane (`R08–R11`).
///
/// Launches headless Chromium/Edge strictly lazily on explicit navigation or
/// `"Open preview"` click and reaps processes off-thread on stop, release, or app quit.
pub struct BrowserPane {
    pub state: Entity<WorkbenchState>,
    pub(super) url_input: Entity<InputState>,
    pub(super) ntp_input: Entity<InputState>,
    pub(super) find_input: Entity<InputState>,
    pub(super) pin_title_input: Entity<InputState>,
    pub(super) pin_url_input: Entity<InputState>,
    viewport: DeviceViewport,
    pub(super) rotated: bool,
    pub(super) zoom_pct: u32,
    pub(super) annotate_active: bool,
    pub(super) menu_open: bool,
    pub(super) find_open: bool,
    pub(super) find_matches: Option<usize>,
    pub(super) device_toolbar_open: bool,
    pub(super) can_go_back: bool,
    pub(super) can_go_forward: bool,
    pub(super) pinned_apps: Vec<PinnedAppRecord>,
    pub(super) pinned_project_id: Option<String>,
    pub(super) pin_form_open: bool,
    pub(super) confirm_delete_pin_id: Option<String>,
    pub(super) current_url: Option<String>,
    surface: EngineSurface,
    last_live_frame: Option<LiveFrame>,
    pub(super) last_inspected: Option<String>,
    worker: Option<SessionWorker>,
    pub(super) worker_seq: u64,
    pub(super) frame_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub(super) surface_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub(super) last_synced_desktop_vp: Option<(u32, u32)>,
    pub(super) last_dark_mode: bool,
    pub(super) pending_url_sync: Option<String>,
    pub(super) pending_clear_pin_inputs: bool,
    pub(super) nav_seq: u64,
    pub(super) find_seq: u64,
    pub(super) worker_task: Option<Task<()>>,
    pub(super) resize_task: Option<Task<()>>,
    pub(super) find_task: Option<Task<()>>,
    pub(super) pin_task: Option<Task<()>>,
    pub(super) standby: bool,
    pub(super) autofill_open: bool,
    pub(super) autofill_loading: bool,
    pub(super) autofill_items: Vec<OriginCredential>,
    pub(super) autofill_error: Option<String>,
    pub(super) autofill_url: Option<String>,
    pub(super) autofill_task: Option<Task<()>>,
    pub(super) pane_focus: FocusHandle,
    pub(super) preview_focus: FocusHandle,
    pub(super) pending_preview_focus: bool,
    pub(super) ime_marked_text: Option<String>,
    pub(super) last_click_pos: Option<gpui::Point<Pixels>>,
    pub(super) nav: sage_browser::TabNavigation,
    pub(super) visible: bool,
    pub(super) frozen: bool,
    pub(super) audible: bool,
    pub(super) muted: bool,
    pub(super) url_focused: bool,
    pub(super) pending_url_select_all: bool,
    pub(super) url_mouse_down_pos: Option<gpui::Point<Pixels>>,
    pub(super) programmatic_url_value: Option<String>,
    omnibox: omnibox::OmniboxState,
    ntp: ntp::NtpState,
    pub(super) last_show_full_url: bool,
    pub(super) mode: BrowserPaneMode,
    pub(super) browser_tab_id: Option<u64>,
    _subscriptions: Vec<Subscription>,
}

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
        let find_input = mk_input("Find in page...", window, cx);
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
        let find_sub =
            cx.subscribe_in(&find_input, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change | InputEvent::PressEnter { .. }) {
                    this.run_find_in_page(cx);
                }
            });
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
            last_synced_desktop_vp: None,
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
            autofill_items: Vec::new(),
            autofill_error: None,
            autofill_url: None,
            autofill_task: None,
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

impl Render for BrowserPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_render_inputs(window, cx);
        self.sync_color_scheme(cx);
        self.sync_desktop_viewport_if_needed(cx);
        let palette = self.state.read(cx).palette();
        let sandbox = self.mode.is_artifact_sandbox();
        v_flex()
            .size_full()
            .min_h_0()
            .relative()
            .bg(palette.card)
            .text_color(palette.text_primary)
            .when(!sandbox, |el| {
                el.track_focus(&self.pane_focus)
                    .key_context(keys::BROWSER_TAB_KEY_CONTEXT)
                    .on_action(cx.listener(|this, _: &keys::BrowserNewTab, _, cx| {
                        this.state
                            .update(cx, |s, cx| s.open_new_browser_tab(None, cx));
                    }))
                    .on_action(cx.listener(|this, _: &keys::BrowserCloseTab, _, cx| {
                        if let Some(id) = this.browser_tab_id {
                            this.state.update(cx, |s, cx| {
                                s.close_right_pane_tab(
                                    crate::state::RightPaneLens::Browser(id),
                                    cx,
                                );
                            });
                        }
                    }))
                    .on_action(
                        cx.listener(|this, _: &keys::BrowserFocusAddressBar, window, cx| {
                            this.focus_address_bar(window, cx);
                        }),
                    )
                    .on_action(
                        cx.listener(|this, _: &keys::BrowserFindInPage, window, cx| {
                            this.open_find_bar(window, cx);
                        }),
                    )
                    .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                        if ev.keystroke.key.eq_ignore_ascii_case("escape")
                            && (this.nav.loading
                                || matches!(this.surface, EngineSurface::Loading { .. }))
                        {
                            this.stop_loading(cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(toolbar::render_toolbar(self, palette, cx))
                    .when(self.find_open, |el| {
                        el.child(toolbar::render_find_bar(self, palette, cx))
                    })
                    .when(self.device_toolbar_open, |el| {
                        el.child(toolbar::render_device_bar(self, palette, cx))
                    })
                    .child(pinned::render_pinned_strip(self, palette, cx))
            })
            .child(preview::render_preview_surface(self, palette, cx))
            .when(!sandbox && self.menu_open, |el| {
                el.child(menu::render_browser_menu(self, palette, cx))
            })
            .when(!sandbox && self.autofill_open, |el| {
                el.child(autofill::render_autofill_popover(self, palette, cx))
            })
            .when(
                !sandbox && self.omnibox.open && !self.omnibox.suggestions.is_empty(),
                |el| el.child(omnibox::render_omnibox_suggestions(self, palette, cx)),
            )
    }
}
