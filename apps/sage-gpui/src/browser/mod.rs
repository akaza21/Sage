//! Lazy opt-in headless Chromium/Edge CDP Live Browser & Pinned Web Apps panel (`R08–R11`).

mod actions;
mod autofill;
mod cdp_input;
mod cdp_pipe;
mod cdp_wire;
mod chromium;
mod chromium_launch;
mod chromium_nav;
mod chromium_viewport;
mod clear_data;
mod comment;
mod comment_cdp;
mod comment_mask;
mod comment_ui;
mod console_drawer;
mod context_menu;
mod dom_scripts;
mod downloads;
mod downloads_actions;
mod downloads_ops;
mod downloads_ui;
mod favicons;
mod fetch;
mod file_chooser;
mod find_in_page;
mod ime_input;
mod init;
pub mod keys;
pub mod lifecycle;
mod media_guard;
mod menu;
mod ntp;
mod omnibox;
mod omnibox_rules;
mod page_dialog;
mod page_picker;
mod picker_question;
mod pin_actions;
mod popup_target;
mod preview;
mod preview_fallback;
mod profile;
mod remote_cdp;
mod sandbox_bridge;
mod sandbox_selection;
mod session;
mod session_sync;
mod shared_host;
mod shared_host_ops;
mod site_info;
pub mod snapshot_cache;
mod snapshot_disk;
mod snapshot_surface;
mod started_navigation;
mod target_handle;
mod teardown;
mod toolbar;
pub mod viewport_hygiene;
mod warm_start;
mod worker;
mod worker_dispatch;
mod worker_idle;
mod worker_queue;

pub(crate) use self::profile::remove_legacy_profile;
pub use cdp_wire::extract_top_level_cdp_id;
pub use chromium_launch::build_chromium_launch_args_for_mode;
pub use clear_data::{
    ClearBrowsingDataReport, ClearBrowsingDataRequest, ClearTimeRange, clear_browsing_data,
    clear_site_data_for_origin, origin_of_url,
};
pub(crate) use comment_mask::downsample_bgra;
pub use console_drawer::{ConsoleDrawerState, ConsoleFilter};
pub use downloads::{
    DownloadRowSnapshot, DownloadRowState, browser_downloads_snapshot, has_active_downloads,
    sync_download_preferences, take_download_toasts,
};
pub use downloads_actions::{
    cancel_download, clear_finished_downloads, discard_dangerous_download, keep_dangerous_download,
    open_download, remove_download, retry_download, show_download_in_folder,
};
pub use downloads_ops::{complete_save_as_download, handle_cdp_download_event};
pub use favicons::{cache_favicon_png, decode_admitted_favicon_data_url, render_site_favicon};
pub(crate) use favicons::{
    downscale_render_image, flush_dropped_favicons, hydrate_favicons_from_history,
};
pub use fetch::{
    COMMON_DEV_PORTS, DEV_PROBE_CACHE_TTL, MAX_URL_BYTES, cached_dev_servers_snapshot,
    cached_local_dev_servers, detect_local_dev_servers, fetch_ntp_refresh_data,
    validate_and_normalize_url,
};
pub use find_in_page::format_find_badge;
pub use keys::{
    BROWSER_PAGE_KEY_CONTEXT, BROWSER_TAB_KEY_CONTEXT, BrowserCloseTab, BrowserFindInPage,
    BrowserFocusAddressBar, BrowserNewTab, BrowserToggleCommentMode, BrowserToggleConsole,
};
pub use lifecycle::{
    AwakeReason, BrowserLifecyclePolicy, BrowserLifecycleStats, BrowserTabLifecycle,
    BrowserTabState, LifecycleAction, MAX_BROWSER_TABS_PER_CHAT,
};
pub(crate) use ntp::render_browser_tab_icon;
pub use ntp::{MAX_NTP_RECENT_ORIGINS, RecentOriginEntry, load_recent_origins};
pub(crate) use omnibox::render_history_suggestion_row;
pub use omnibox::{
    MAX_OMNIBOX_SUGGESTIONS, OmniboxDecision, OmniboxSuggestion, UrlSecurityKind,
    format_display_url, looks_like_url, query_history_suggestions, resolve_omnibox_input,
    sanitize_history_url, search_url, url_security_kind,
};
pub(crate) use omnibox_rules::format_suggestion_url;
pub use pin_actions::{match_pinned_app, normalize_pin_url};
pub use popup_target::{PopupTargetAction, classify_popup_target};
pub use preview_fallback::{BrowserNavError, sanitize_browser_toast_error};
pub use profile::{
    PROFILE_LOCK_FALLBACK_TOAST, PreparedProfile, cleanup_legacy_sibling_browser_profile_checked,
    host_browser_profile_dir, prepare_browser_profile, prepare_host_browser_profile,
};
pub(crate) use remote_cdp::execute_remote_browser_command;
pub use sandbox_bridge::{
    BridgeRejectReason, MAX_BRIDGE_EXPORT_BYTES, MAX_BRIDGE_PAYLOAD_BYTES, MAX_BRIDGE_TEXT_CHARS,
    SANDBOX_BRIDGE_BINDING, SANDBOX_BRIDGE_JS, SandboxBridgeEvent, SandboxBridgeHandler,
    mcp_error_reply_payload, mcp_init_reply_payload, mcp_message_reply_payload,
    parse_sandbox_bridge_message, rejected_mcp_request_reply, sanitize_bridge_filename,
    sanitize_export_filename, strip_invisible_unicode, theme_bridge_payload, update_bridge_payload,
};
pub use sandbox_selection::{
    MAX_SANDBOX_MARKS, MAX_SANDBOX_SELECTION_CHARS, ParsedSandboxSelection, SandboxAnnotationMark,
    SandboxSelection, SandboxSelectionHandler, clamp_sandbox_selection, encode_sandbox_marks_json,
    parse_sandbox_selection_payload,
};
pub use shared_host::{
    shared_host_is_alive, shared_host_is_alive_or_launching, shared_host_memory_breakdown,
    shared_host_memory_bytes,
};
pub use snapshot_cache::{
    BrowserSnapshotCache, CachedSnapshotFrame, MAX_DISK_BYTES, MAX_DISK_FILES, MAX_RAM_BYTES,
    MAX_RAM_ENTRIES, MAX_SNAPSHOT_JPEG_BYTES, SnapshotKey, SnapshotRecord, decode_snapshot_record,
    is_cacheable_snapshot_url, scrub_origin_snapshots, snapshot_clear_generation,
    write_pinned_to_disk_checked,
};
pub(crate) use target_handle::AdoptedPopupHandle;
pub use teardown::has_active_browser_downloads_for_tab;
pub use viewport_hygiene::{
    ARTIFACT_SANDBOX_GUARD_JS, ArtifactSandboxConfig, BrowserPaneMode,
    MAX_SANDBOX_RETAINED_JPEG_BYTES, PhysicalViewport, compute_physical_browser_viewport,
    desktop_viewport_needs_sync, emulated_color_scheme_params, is_sandbox_request_allowed,
    prefers_color_scheme_value, retain_sandbox_frame_jpeg, sandbox_fetch_command,
    sanitize_url_for_persistence, sanitize_url_for_prompt,
};
pub(crate) use warm_start::{clear_remote_host_proxy_ports, set_tab_host_context};
pub use worker_idle::{screencast_deliveries_total, screencast_deliveries_while_frozen};

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Bounds, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement, ParentElement,
    Pixels, Render, Styled, Subscription, Task, Window, prelude::FluentBuilder as _,
};
use gpui_component::{input::InputState, v_flex};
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
    pub(super) prompt_input: Entity<InputState>,
    page_dialog: Option<page_dialog::PageDialog>,
    pub(super) dialog_focus: FocusHandle,
    page_picker: Option<page_picker::PagePicker>,
    picker: page_picker::PickerView,
    file_window: file_chooser::FileWindow,
    viewport: DeviceViewport,
    pub(super) rotated: bool,
    pub(super) zoom_pct: u32,
    pub(super) comment_mode: bool,
    comment_drag: Option<comment::CommentDrag>,
    annotation: comment::AnnotationState,
    pub(super) last_comment_hover: Option<(std::time::Instant, f64, f64)>,
    pub(super) console: console_drawer::ConsoleDrawerState,
    pub(super) menu_open: bool,
    pub(super) downloads_open: bool,
    nav_history_menu: Option<context_menu::NavHistoryMenu>,
    page_context_menu: Option<context_menu::PageContextMenuState>,
    pub(super) last_downloads_rev: u64,
    pub(super) downloads_watch_task: Option<Task<()>>,
    pub(super) find_open: bool,
    find_matches: Option<find_in_page::FindResult>,
    pub(super) device_toolbar_open: bool,
    pub(super) can_go_back: bool,
    pub(super) can_go_forward: bool,
    pub(super) pinned_apps: Vec<PinnedAppRecord>,
    pub(super) pinned_project_id: Option<String>,
    pub(super) applied_pinned_rev: u64,
    pub(super) pin_form_open: bool,
    pub(super) current_url: Option<String>,
    surface: EngineSurface,
    last_live_frame: Option<LiveFrame>,
    worker: Option<SessionWorker>,
    pub(super) worker_seq: u64,
    pub(super) frame_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub(super) surface_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub(super) measured_layout: MeasuredLayoutCell,
    pub(super) display_scale: f64,
    pub(super) last_synced_desktop_vp: Option<(u32, u32)>,
    pub(super) last_synced_display_scale: f64,
    /// `Page.captureScreenshot` RPCs issued by this pane's engine sessions (`W57-P2-2`).
    pub(super) capture_count: std::sync::Arc<std::sync::atomic::AtomicU64>,
    pub(super) last_dark_mode: bool,
    pub(super) pending_url_sync: Option<String>,
    pub(super) pending_clear_pin_inputs: bool,
    pub(super) nav_seq: u64,
    /// The `nav_seq` of an address that is being opened: the page before it no longer names the tab.
    pub(super) opening_seq: Option<u64>,
    pub(super) find_seq: u64,
    pub(super) find_in_flight: bool,
    pub(super) find_pending_step: i32,
    pub(super) worker_task: Option<Task<()>>,
    pub(super) resize_task: Option<Task<()>>,
    pub(super) resize_trailing_pending: bool,
    pub(super) pending_wake_capture: bool,
    pub(super) history_flush_task: Option<Task<()>>,
    pub(super) find_task: Option<Task<()>>,
    pub(super) pin_task: Option<Task<()>>,
    pub(super) pin_refresh_task: Option<Task<()>>,
    pub(super) snapshot_decode_task: Option<Task<()>>,
    pub(super) standby: bool,
    pub(super) autofill_open: bool,
    pub(super) autofill_loading: bool,
    pub(super) autofill_delay: crate::loading::DelayedLoadTracker,
    pub(super) autofill_items: Vec<OriginCredential>,
    pub(super) autofill_error: Option<String>,
    pub(super) autofill_url: Option<String>,
    pub(super) autofill_task: Option<Task<()>>,
    pub(super) autofill_has_saved: bool,
    pub(super) autofill_probe_origin: Option<String>,
    pub(super) autofill_probe_task: Option<Task<()>>,
    pub(super) pane_focus: FocusHandle,
    pub(super) preview_focus: FocusHandle,
    pub(super) menu_trigger_focus: FocusHandle,
    pub(super) site_info_focus: FocusHandle,
    pub(super) menu_focus: FocusHandle,
    pub(super) menu_opener: FocusHandle,
    pub(super) pending_preview_focus: bool,
    pub(super) pointer_selecting: bool,
    pub(super) pointer_presses: u64,
    pub(super) last_pointer_css: Option<(f64, f64)>,
    pub(super) last_pointer_move: Option<std::time::Instant>,
    pub(super) hover_trailing: Option<(f64, f64)>,
    pub(super) hover_flush_task: Option<Task<()>>,
    pub(super) ime_marked_text: Option<String>,
    pub(super) last_click_pos: Option<gpui::Point<Pixels>>,
    pub(super) nav: sage_browser::TabNavigation,
    pub(super) visible: bool,
    pub(super) frozen: bool,
    pub(super) audible: bool,
    pub(super) muted: bool,
    pub(super) url_focused: bool,
    pub(super) url_dirty: bool,
    pub(super) programmatic_url_value: Option<String>,
    omnibox: omnibox::OmniboxState,
    ntp: ntp::NtpState,
    pub(super) mode: BrowserPaneMode,
    sandbox_selection: Option<SandboxSelectionHandler>,
    sandbox_bridge: Option<SandboxBridgeHandler>,
    pub(crate) browser_tab_id: Option<u64>,
    _subscriptions: Vec<Subscription>,
}

impl BrowserPane {
    pub(crate) fn is_live(&self) -> bool {
        self.worker.is_some()
    }
    pub(crate) fn is_idle(&self) -> bool {
        self.worker.is_none() && matches!(self.surface, EngineSurface::Idle)
    }
    pub fn is_artifact_sandbox(&self) -> bool {
        self.mode.is_artifact_sandbox()
    }
    pub fn current_url(&self) -> Option<&str> {
        self.current_url.as_deref()
    }
    /// `Page.captureScreenshot` RPCs issued by this pane's engine sessions (`W57-P2-2`).
    pub fn screenshot_capture_count(&self) -> u64 {
        self.capture_count
            .load(std::sync::atomic::Ordering::Relaxed)
    }
    pub fn synced_desktop_viewport(&self) -> Option<(u32, u32)> {
        self.last_synced_desktop_vp
    }
    fn live_frame_backdrop(&self, frame: &LiveFrame, fallback_bg: gpui::Hsla) -> gpui::Hsla {
        if self.viewport == DeviceViewport::Desktop {
            frame.edge_bg.map(gpui::Hsla::from).unwrap_or(fallback_bg)
        } else {
            fallback_bg
        }
    }
    pub fn live_frame_edge_bg(&self) -> Option<gpui::Rgba> {
        match &self.surface {
            EngineSurface::Live(f) => f.edge_bg,
            _ => None,
        }
    }
}

pub(super) type MeasuredLayoutCell = Rc<Cell<Option<(u32, u32, u32)>>>;

impl Render for BrowserPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.display_scale = f64::from(window.scale_factor()).clamp(1.0, 4.0);
        self.sync_render_inputs(window, cx);
        let menu_is_open = self.menu_open || self.omnibox.site_info_open;
        if !menu_is_open && self.menu_focus.contains_focused(window, cx) {
            window.focus(&self.menu_opener, cx);
        }
        self.sync_color_scheme(cx);
        self.sync_desktop_viewport_if_needed(cx);
        let palette = self.state.read(cx).palette();
        let sandbox = self.mode.is_artifact_sandbox();
        if !sandbox {
            self.poll_downloads_side_effects(window, cx);
        }
        v_flex()
            .size_full()
            .min_h_0()
            .relative()
            .bg(palette.card)
            .text_color(palette.text_primary)
            .when(!sandbox, |el| {
                keys::with_page_commands(el, cx)
                    .track_focus(&self.pane_focus)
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
                    .on_action(cx.listener(|this, _: &keys::BrowserFindInPage, w, cx| {
                        this.open_find_bar(w, cx);
                    }))
                    .on_action(
                        cx.listener(|this, _: &keys::BrowserToggleCommentMode, w, cx| {
                            this.toggle_comment_mode(w, cx);
                        }),
                    )
                    .on_action(cx.listener(|this, _: &keys::BrowserToggleConsole, _, cx| {
                        this.toggle_console_drawer(cx);
                    }))
                    .on_action(
                        cx.listener(|this, _: &crate::shell::DismissOverlay, _, cx| {
                            if !this.dismiss_pane_popovers(cx) {
                                cx.propagate();
                            }
                        }),
                    )
                    .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, w, cx| {
                        this.handle_pane_escape(ev, w, cx);
                    }))
                    .child(toolbar::render_toolbar(self, palette, window, cx))
                    .when(self.device_toolbar_open, |el| {
                        el.child(toolbar::render_device_bar(self, palette, cx))
                    })
            })
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(preview::render_preview_surface(self, palette, cx))
                    .when(!sandbox && self.find_open, |el| {
                        el.child(find_in_page::render_find_bar(self, palette, cx))
                    })
                    .children(page_dialog::render_page_dialog(self, palette, cx))
                    .children(page_picker::render_page_picker(self, palette, window, cx)),
            )
            .when(!sandbox && self.console.open, |el| {
                el.child(console_drawer::render_console_drawer(self, palette, cx))
            })
            .when(!sandbox, |el| {
                el.children(site_info::render_pane_popovers(self, palette, window, cx))
            })
    }
}
