//! Lazy opt-in headless Chromium/Edge CDP Live Browser & Pinned Web Apps panel (`R08–R11`).

mod actions;
mod autofill;
mod cdp_input;
mod cdp_ws;
mod chromium;
mod chromium_launch;
mod dom_scripts;
mod fetch;
mod menu;
mod pin_actions;
mod pinned;
mod preview;
mod preview_fallback;
mod toolbar;
pub mod viewport_hygiene;
mod worker;

pub use viewport_hygiene::{
    compute_browser_viewport, desktop_viewport_needs_sync, emulated_color_scheme_params,
    prefers_color_scheme_value, sanitize_url_for_prompt,
};

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AppContext as _, Bounds, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, Pixels, Render, Styled, Subscription, Task, Window,
    div, prelude::FluentBuilder as _,
};
use gpui_component::{
    input::{InputEvent, InputState},
    v_flex,
};
use sage_workbench_store::PinnedAppRecord;

use crate::runtime::{OriginCredential, exact_autofill_origin};
use crate::state::WorkbenchState;
use cdp_input::LiveFrame;
use fetch::PreviewState;
use worker::SessionWorker;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum DeviceViewport {
    #[default]
    Desktop,
    Tablet,
    Mobile,
}

impl DeviceViewport {
    pub(super) const ALL: [Self; 3] = [Self::Desktop, Self::Tablet, Self::Mobile];

    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::Desktop => "browser-vp-desktop",
            Self::Tablet => "browser-vp-tablet",
            Self::Mobile => "browser-vp-mobile",
        }
    }

    pub(super) const fn dimensions(self, rotated: bool) -> (u32, u32) {
        let (w, h) = match self {
            Self::Desktop => (1024, 720),
            Self::Tablet => (768, 1024),
            Self::Mobile => (390, 844),
        };
        if rotated { (h, w) } else { (w, h) }
    }

    pub(super) const fn is_mobile(self) -> bool {
        matches!(self, Self::Mobile)
    }

    pub(super) const fn max_width_px(self, rotated: bool) -> Option<f32> {
        match self {
            Self::Desktop => None,
            Self::Tablet | Self::Mobile => Some(self.dimensions(rotated).0 as f32),
        }
    }
}

#[derive(Default)]
enum EngineSurface {
    #[default]
    Idle,
    Loading {
        url: String,
        message: String,
    },
    Live(LiveFrame),
    Fallback {
        state: PreviewState,
        engine_note: Option<String>,
    },
}

/// Cross-platform Live Browser Preview & Pinned Web Apps pane (`R08–R11`).
///
/// Launches headless Chromium/Edge strictly lazily on explicit navigation or
/// `"Open preview"` click and reaps processes off-thread on stop, release, or app quit.
pub struct BrowserPane {
    pub state: Entity<WorkbenchState>,
    pub(super) url_input: Entity<InputState>,
    pub(super) find_input: Entity<InputState>,
    pub(super) pin_title_input: Entity<InputState>,
    pub(super) pin_url_input: Entity<InputState>,
    pub(super) viewport: DeviceViewport,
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
    pub(super) autofill_open: bool,
    pub(super) autofill_loading: bool,
    pub(super) autofill_items: Vec<OriginCredential>,
    pub(super) autofill_error: Option<String>,
    pub(super) autofill_url: Option<String>,
    pub(super) autofill_task: Option<Task<()>>,
    pub(super) preview_focus: FocusHandle,
    pub(super) visible: bool,
    _subscriptions: Vec<Subscription>,
}

impl BrowserPane {
    pub fn new(state: Entity<WorkbenchState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let url_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("http://127.0.0.1:3000 or https://...")
        });
        let find_input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in page..."));
        let pin_title_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("App title (e.g. Local Dev)"));
        let pin_url_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("http://127.0.0.1:3000"));

        let url_sub = cx.subscribe_in(
            &url_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let raw = this.url_input.read(cx).value().to_string();
                    this.load_url(raw, window, cx);
                }
            },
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
        let release_sub = cx.on_release(|this, cx| {
            if let EngineSurface::Live(old) =
                std::mem::replace(&mut this.surface, EngineSurface::Idle)
            {
                crate::editor::image_tab::drop_render_image(old.image, cx);
            }
            if let Some(worker) = this.worker.take() {
                worker.shutdown();
            }
        });
        let quit_sub = cx.on_app_quit(|this, cx| {
            this.state
                .read(cx)
                .runtime
                .passwords()
                .clear_clipboard_on_exit();
            this.clear_autofill_state();
            this.replace_surface(EngineSurface::Idle, cx);
            this.worker_task = None;
            let worker = this.worker.take();
            let executor = cx.background_executor().clone();
            async move {
                if let Some(worker) = worker {
                    executor
                        .spawn(async move {
                            worker.shutdown_and_wait(Duration::from_millis(800));
                        })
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
        let mut pane = Self {
            state,
            url_input,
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
            autofill_open: false,
            autofill_loading: false,
            autofill_items: Vec::new(),
            autofill_error: None,
            autofill_url: None,
            autofill_task: None,
            preview_focus: cx.focus_handle(),
            visible: true,
            _subscriptions: vec![
                url_sub,
                find_sub,
                pin_url_sub,
                state_sub,
                release_sub,
                quit_sub,
            ],
        };
        pane.refresh_pinned_apps_async(project_id, cx);
        pane
    }

    pub(super) fn is_live(&self) -> bool {
        self.worker.is_some()
    }

    pub(crate) fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if let Some(worker) = &self.worker {
            worker.submit_command(self.nav_seq, worker::WorkerCommand::SetScreencast(visible));
        }
        cx.notify();
    }

    pub(crate) fn tab_title(&self) -> Option<&str> {
        match &self.surface {
            EngineSurface::Live(frame) => {
                let title = frame.title.trim();
                (!title.is_empty()).then_some(title)
            }
            _ => None,
        }
    }

    pub(super) fn can_autofill(&self) -> bool {
        self.is_live()
            && self
                .current_url
                .as_deref()
                .and_then(exact_autofill_origin)
                .is_some()
    }

    pub(crate) fn load_url(&mut self, raw: String, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_open = false;
        self.clear_autofill_state();
        let normalized = match fetch::validate_and_normalize_url(&raw) {
            Ok(url) => url.to_string(),
            Err(message) => {
                self.replace_surface(
                    EngineSurface::Fallback {
                        state: PreviewState::Error {
                            url: raw.trim().to_owned(),
                            message,
                        },
                        engine_note: None,
                    },
                    cx,
                );
                cx.notify();
                return;
            }
        };
        self.url_input.update(cx, |input, cx| {
            input.set_value(normalized.clone(), window, cx)
        });
        self.current_url = Some(normalized.clone());
        self.navigate_live_or_fallback(normalized, cx);
    }
}

impl Render for BrowserPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.is_live()
            || self
                .autofill_url
                .as_deref()
                .is_some_and(|url| self.current_url.as_deref() != Some(url))
        {
            self.clear_autofill_state();
        }
        if let Some(url) = self.pending_url_sync.take() {
            self.url_input
                .update(cx, |input, cx| input.set_value(url, window, cx));
        }
        if self.pending_clear_pin_inputs {
            self.pending_clear_pin_inputs = false;
            self.pin_title_input
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.pin_url_input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.sync_color_scheme(cx);
        self.sync_desktop_viewport_if_needed(cx);
        let palette = self.state.read(cx).palette();
        let has_popover = self.menu_open || self.autofill_open;
        v_flex()
            .size_full()
            .min_h_0()
            .relative()
            .bg(palette.card)
            .text_color(palette.text_primary)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" && (this.menu_open || this.autofill_open) {
                    this.menu_open = false;
                    this.clear_autofill_state();
                    cx.stop_propagation();
                    cx.notify();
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
            .child(preview::render_preview_surface(self, palette, cx))
            .when(has_popover, |el| {
                el.child(
                    div()
                        .id("browser-popover-scrim")
                        .absolute()
                        .inset_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.menu_open = false;
                                this.clear_autofill_state();
                                cx.notify();
                            }),
                        )
                        .when(self.menu_open, |scrim| {
                            scrim.child(menu::render_browser_menu(self, palette, cx))
                        })
                        .when(self.autofill_open, |scrim| {
                            scrim.child(autofill::render_autofill_popover(self, palette, cx))
                        }),
                )
            })
    }
}
