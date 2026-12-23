//! Transient shell overlays (onboarding, quit question, lightbox)
//! plus the bottom-right Toast notification stack.

use std::collections::HashMap;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Render, Styled as _, Subscription, Task, Window,
    div, hsla, prelude::FluentBuilder as _, px,
};

use crate::state::{ActiveOverlay, WorkbenchState};
use crate::theme::SagePalette;

use super::lightbox::render_image_lightbox;
use super::messages::{message_corner, render_message_list, shown_toasts};
use super::onboarding::OnboardingView;
use super::overlay_parts::{render_toasts, sync_toast_timers};

pub(crate) struct OverlayHost {
    state: Entity<WorkbenchState>,
    onboarding_view: Entity<OnboardingView>,
    dialog_focus: FocusHandle,
    last_overlay: Option<ActiveOverlay>,
    toast_timers: HashMap<u64, Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl OverlayHost {
    pub(crate) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let onboarding_view = cx.new(|cx| OnboardingView::new(state.clone(), window, cx));
        let state_sub = cx.observe_in(&state, window, |this, _, window, cx| {
            this.sync_overlay(window, cx);
        });
        let dialog_focus = cx.focus_handle();
        let dialog_sub = cx.on_focus_out(&dialog_focus, window, |this, _, window, cx| {
            if this.state.read(cx).overlay == Some(ActiveOverlay::ConfirmQuit)
                && !this.dialog_focus.contains_focused(window, cx)
            {
                window.focus(&this.dialog_focus, cx);
            }
        });

        Self {
            state,
            onboarding_view,
            dialog_focus,
            last_overlay: None,
            toast_timers: HashMap::new(),
            _subscriptions: vec![state_sub, dialog_sub],
        }
    }

    fn sync_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        super::close_guard::quit_once_everything_is_saved(&self.state, window, cx);
        let current = self.state.read(cx).overlay;
        if current != self.last_overlay {
            self.last_overlay = current;
            match current {
                Some(ActiveOverlay::Onboarding) => {
                    self.onboarding_view
                        .update(cx, |v, cx| v.reset_to_step_zero(window, cx));
                }
                Some(ActiveOverlay::ConfirmQuit) => window.focus(&self.dialog_focus, cx),
                _ => {}
            }
        }
        sync_toast_timers(&mut self.toast_timers, &self.state, cx);
        cx.notify();
    }

    fn render_overlay_modal(
        &self,
        overlay: ActiveOverlay,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let backdrop_state = self.state.clone();
        let card = match overlay {
            ActiveOverlay::Onboarding => self.onboarding_view.clone().into_any_element(),
            ActiveOverlay::ConfirmQuit => {
                let s = self.state.read(cx);
                let active = s.active_turn_count().max(s.confirm_quit_active_turns);
                super::close_guard::render_confirm_quit_modal(
                    &self.state,
                    active,
                    &s.unsaved_files(),
                    self.dialog_focus.clone(),
                    palette,
                )
                .into_any_element()
            }
            _ => return div().into_any_element(),
        };

        let centered = overlay == ActiveOverlay::ConfirmQuit;
        // S-012: dim the full window (including title bar and left rail) beneath modals.
        let scrim_alpha = if palette.is_dark { 0.80 } else { 0.50 };
        div()
            .id("overlay-backdrop")
            .absolute()
            .inset_0()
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
}

impl Render for OverlayHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = self.state.read(cx);
        let (overlay, lightbox, toasts, undo_archive, marked_done) = (
            snap.overlay,
            snap.lightbox.clone(),
            shown_toasts(snap),
            snap.undo_archive.clone(),
            snap.marked_done_count(),
        );
        let palette = snap.palette();
        let corner = message_corner(snap.window_mode);

        let message_list = render_message_list(&self.state, palette, cx);
        let has_toasts = !toasts.is_empty() || undo_archive.is_some() || marked_done.is_some();
        if overlay.is_none() && lightbox.is_none() && !has_toasts && message_list.is_none() {
            return div().into_any_element();
        }
        let mut root = div().size_full().relative();
        if let Some(active) = overlay {
            root = root.child(self.render_overlay_modal(active, palette, cx));
        }
        if let Some(lb) = lightbox.as_ref() {
            let snap_ref = self.state.read(cx);
            root = root.child(render_image_lightbox(lb, snap_ref, &self.state, palette));
        }
        if has_toasts {
            root = root.child(render_toasts(
                &self.state,
                corner,
                toasts,
                undo_archive.as_ref(),
                marked_done,
                palette,
            ));
        }
        root.children(message_list).into_any_element()
    }
}
