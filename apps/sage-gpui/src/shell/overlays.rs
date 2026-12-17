//! Transient shell overlays (Quick Open, Command Palette, Chat Search, Overview, Settings)
//! plus the bottom-right Toast notification stack.

use std::collections::HashMap;

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, Render, Size, Styled as _, Subscription, Task, Window, div, hsla,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{IconName, v_flex};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::project::WorkspaceEntry;

use crate::settings::SettingsView;
use crate::state::{ActiveOverlay, WorkbenchState};
use crate::theme::SagePalette;

use super::chat_search::{ChatSearchState, run_chat_search_job};
use super::chat_search_text::{render_chat_search_loading, render_chat_search_row};
use super::commands::{CommandId, execute_command, filter_commands_for_mode};
use super::lightbox::render_image_lightbox;
use super::onboarding::OnboardingView;
use super::overlay_parts::{
    empty_hint, palette_row, render_palette_shell, render_toasts, settings_modal_shell,
    sync_toast_timers,
};
use super::quick_open::QuickOpenState;

pub(crate) struct OverlayHost {
    state: Entity<WorkbenchState>,
    query_input: Entity<InputState>,
    settings_view: Entity<SettingsView>,
    onboarding_view: Entity<OnboardingView>,
    last_overlay: Option<ActiveOverlay>,
    quick_open: QuickOpenState,
    chat_search: ChatSearchState,
    chat_search_task: Option<Task<()>>,
    toast_timers: HashMap<u64, Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl OverlayHost {
    pub(crate) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query_input = cx.new(|cx| InputState::new(window, cx).placeholder("Type to search…"));
        let settings_view = cx.new(|cx| SettingsView::new(state.clone(), window, cx));
        let onboarding_view = cx.new(|cx| OnboardingView::new(state.clone(), window, cx));
        let state_sub = cx.observe_in(&state, window, |this, _, window, cx| {
            this.sync_overlay(window, cx);
        });
        let input_sub = cx.subscribe_in(
            &query_input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    if this.state.read(cx).overlay == Some(ActiveOverlay::ChatSearch) {
                        let q = this.query_input.read(cx).value().to_string();
                        this.refresh_chat_search(q, cx);
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.activate_top_match(window, cx),
                InputEvent::Focus | InputEvent::Blur => {}
            },
        );

        Self {
            state,
            query_input,
            settings_view,
            onboarding_view,
            last_overlay: None,
            quick_open: QuickOpenState::new(),
            chat_search: ChatSearchState::new(),
            chat_search_task: None,
            toast_timers: HashMap::new(),
            _subscriptions: vec![state_sub, input_sub],
        }
    }

    fn refresh_chat_search(&mut self, query: String, cx: &mut Context<Self>) {
        let (runtime, containers) = {
            let s = self.state.read(cx);
            (
                s.runtime.clone(),
                s.all_chat_containers().cloned().collect(),
            )
        };
        let Some(job) = self.chat_search.begin_refresh(runtime, containers, query) else {
            self.chat_search_task = None;
            return;
        };
        let search_gen = job.search_gen;
        self.chat_search_task = Some(cx.spawn(async move |this, cx| {
            let hits = cx
                .background_executor()
                .spawn(async move { run_chat_search_job(job) })
                .await;
            let _ = this.update(cx, |host, cx| {
                if host.chat_search.apply_results(search_gen, hits) {
                    host.chat_search_task = None;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn finish_quick_open_index(
        &mut self,
        result: sage_core::error::AppResult<(Vec<WorkspaceEntry>, bool)>,
        cx: &mut Context<Self>,
    ) {
        self.quick_open.apply_index(result);
        sync_toast_timers(&mut self.toast_timers, &self.state, cx);
        cx.notify();
    }

    fn sync_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.state.read(cx).overlay;
        if current != self.last_overlay {
            self.last_overlay = current;
            self.quick_open.clear();
            self.chat_search.clear();
            self.chat_search_task = None;
            match current {
                Some(
                    ActiveOverlay::QuickOpen
                    | ActiveOverlay::CommandPalette
                    | ActiveOverlay::ChatSearch,
                ) => {
                    self.query_input.update(cx, |input, cx| {
                        input.set_value("", window, cx);
                        input.focus(window, cx);
                    });
                    if current == Some(ActiveOverlay::QuickOpen) {
                        self.quick_open.spawn_index(&self.state, cx);
                    } else if current == Some(ActiveOverlay::ChatSearch) {
                        self.refresh_chat_search(String::new(), cx);
                    }
                }
                Some(ActiveOverlay::Onboarding) => {
                    self.onboarding_view
                        .update(cx, |v, cx| v.reset_to_step_zero(window, cx));
                }
                _ => {}
            }
        }
        sync_toast_timers(&mut self.toast_timers, &self.state, cx);
        cx.notify();
    }

    fn close_overlay(&self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.overlay = None;
            cx.notify();
        });
    }

    fn activate_top_match(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query_input.read(cx).value().to_string();
        match self.state.read(cx).overlay {
            Some(ActiveOverlay::QuickOpen) => {
                if let Some(entry) = self.quick_open.filter(&query).first().copied().cloned() {
                    self.state.update(cx, |s, cx| {
                        s.overlay = None;
                        s.open_file_in_editor(entry.resource, cx);
                    });
                }
            }
            Some(ActiveOverlay::CommandPalette) => {
                let mode = self.state.read(cx).window_mode;
                if let Some(spec) = filter_commands_for_mode(&query, Some(mode))
                    .first()
                    .copied()
                {
                    self.run_command(spec.id, window, cx);
                }
            }
            Some(ActiveOverlay::ChatSearch) => {
                if let Some(hit) = self.chat_search.results().first().cloned() {
                    self.select_chat_match(hit.project_id, hit.chat_id, cx);
                }
            }
            _ => {}
        }
    }

    fn run_command(&self, id: CommandId, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlay(cx);
        execute_command(id, &self.state, window, cx);
    }

    fn select_chat_match(&self, project_id: String, chat_id: String, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.overlay = None;
            s.set_window_mode(WorkbenchWindowMode::Agent, cx);
            s.select_chat_in_project(&project_id, chat_id, cx);
        });
    }

    fn render_overlay_modal(
        &self,
        overlay: ActiveOverlay,
        viewport: Size<Pixels>,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if overlay == ActiveOverlay::Overview {
            // In Agent mode, `ChatPane` anchors Overview strictly below its 44px header inside
            // the active chat pane boundary so it never overlaps the header or right pane.
            if self.state.read(cx).window_mode == WorkbenchWindowMode::Agent {
                return div().into_any_element();
            }
            return super::overview::render_overview_scrim(
                &self.state,
                palette,
                cx.listener(|this, _, _, cx| this.close_overlay(cx)),
                cx,
            );
        }
        let backdrop_state = self.state.clone();
        let card = match overlay {
            ActiveOverlay::QuickOpen => {
                let query = self.query_input.read(cx).value().to_string();
                let has_project = self.state.read(cx).active_project.is_some();
                let body = self
                    .quick_open
                    .render_body(has_project, &query, &self.state, palette);
                render_palette_shell(
                    560.0,
                    "Quick Open",
                    IconName::Search,
                    &self.query_input,
                    body,
                    palette,
                    cx.listener(|this, _, _, cx| this.close_overlay(cx)),
                )
                .into_any_element()
            }
            ActiveOverlay::CommandPalette => {
                self.render_command_palette(palette, cx).into_any_element()
            }
            ActiveOverlay::ChatSearch => self.render_chat_search(palette, cx).into_any_element(),
            ActiveOverlay::SettingsModal => settings_modal_shell(
                self.settings_view.clone(),
                viewport,
                palette,
                cx.listener(|this, _, _, cx| this.close_overlay(cx)),
            )
            .into_any_element(),
            ActiveOverlay::Onboarding => self.onboarding_view.clone().into_any_element(),
            ActiveOverlay::ConfirmQuit => {
                let s = self.state.read(cx);
                let active = s.active_turn_count().max(s.confirm_quit_active_turns);
                super::close_guard::render_confirm_quit_modal(&self.state, active, palette)
                    .into_any_element()
            }
            ActiveOverlay::Overview => unreachable!(),
        };

        let centered = matches!(
            overlay,
            ActiveOverlay::SettingsModal | ActiveOverlay::ConfirmQuit
        );
        let leave_rail_interactive = overlay == ActiveOverlay::SettingsModal
            && self.state.read(cx).window_mode == WorkbenchWindowMode::Agent;
        // S-012: dim bright white web pages clearly beneath Settings and transient modals.
        let scrim_alpha = if palette.is_dark { 0.80 } else { 0.50 };
        div()
            .id("overlay-backdrop")
            .absolute()
            .when(leave_rail_interactive, |d| {
                d.top(px(40.0)).bottom_0().right_0().left(px(48.0))
            })
            .when(!leave_rail_interactive, |d| d.inset_0())
            .occlude()
            .flex()
            .justify_center()
            .when(centered, |d| d.items_center().py(px(16.0)))
            .when(!centered, |d| d.items_start().pt(px(72.0)))
            .bg(hsla(0.0, 0.0, 0.0, scrim_alpha))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                backdrop_state.update(cx, |s, cx| {
                    if s.overlay == Some(ActiveOverlay::Onboarding) {
                        s.complete_onboarding(cx);
                    } else {
                        s.overlay = None;
                        cx.notify();
                    }
                });
            })
            .child(card)
            .into_any_element()
    }

    fn render_command_palette(
        &self,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mode = self.state.read(cx).window_mode;
        let matches = filter_commands_for_mode(&self.query_input.read(cx).value(), Some(mode));
        let body = if matches.is_empty() {
            empty_hint("No matching commands.", palette).into_any_element()
        } else {
            v_flex()
                .gap(px(2.0))
                .children(matches.into_iter().enumerate().map(|(ix, spec)| {
                    let id = spec.id;
                    palette_row(
                        ("cmd-row", ix),
                        spec.icon.clone(),
                        spec.label.to_owned(),
                        spec.shortcut.to_owned(),
                        ix == 0,
                        palette,
                        cx.listener(move |this, _, window, cx| this.run_command(id, window, cx)),
                    )
                }))
                .into_any_element()
        };
        render_palette_shell(
            560.0,
            "Command Palette",
            IconName::SquareTerminal,
            &self.query_input,
            body,
            palette,
            cx.listener(|this, _, _, cx| this.close_overlay(cx)),
        )
    }

    fn render_chat_search(&self, palette: SagePalette, cx: &mut Context<Self>) -> impl IntoElement {
        let matches = self.chat_search.results();
        let pending = self.chat_search.is_pending();
        let query = self.chat_search.query();
        let body = if matches.is_empty() && pending {
            render_chat_search_loading("chat-search-spinner", true, palette)
        } else if matches.is_empty() {
            empty_hint("No matching chats.", palette).into_any_element()
        } else {
            v_flex()
                .gap(px(2.0))
                .children(matches.iter().enumerate().map(|(ix, hit)| {
                    let pid = hit.project_id.clone();
                    let cid = hit.chat_id.clone();
                    render_chat_search_row(
                        ix,
                        hit,
                        query,
                        ix == 0,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            this.select_chat_match(pid.clone(), cid.clone(), cx)
                        }),
                    )
                }))
                .when(pending, |col| {
                    col.child(render_chat_search_loading(
                        "chat-search-tail-spinner",
                        false,
                        palette,
                    ))
                })
                .into_any_element()
        };
        render_palette_shell(
            600.0,
            "Search Chats",
            IconName::Inbox,
            &self.query_input,
            body,
            palette,
            cx.listener(|this, _, _, cx| this.close_overlay(cx)),
        )
    }
}

impl Render for OverlayHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = self.state.read(cx);
        let (overlay, lightbox, toasts, undo_archive) = (
            snap.overlay,
            snap.lightbox.clone(),
            snap.toasts.clone(),
            snap.undo_archive.clone(),
        );
        let palette = snap.palette();
        let viewport = window.viewport_size();

        if overlay.is_none() && lightbox.is_none() && toasts.is_empty() && undo_archive.is_none() {
            return div().into_any_element();
        }
        let mut root = div().size_full().relative();
        if let Some(active) = overlay {
            root = root.child(self.render_overlay_modal(active, viewport, palette, cx));
        }
        if let Some(lb) = lightbox.as_ref() {
            let snap_ref = self.state.read(cx);
            root = root.child(render_image_lightbox(lb, snap_ref, &self.state, palette));
        }
        if !toasts.is_empty() || undo_archive.is_some() {
            root = root.child(render_toasts(
                &self.state,
                &toasts,
                undo_archive.as_ref(),
                palette,
            ));
        }
        root.into_any_element()
    }
}
