//! Transient shell overlays (onboarding, quit question, lightbox)
//! plus the bottom-right Toast notification stack.

use std::collections::HashMap;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Render, Styled as _,
    Subscription, Task, Window, div, prelude::FluentBuilder as _, px,
};

use crate::settings::OnboardingView;
use sage_gpui_core::state::{ActiveOverlay, WorkbenchState};
use sage_gpui_core::theme::SagePalette;

use super::agent_sign_in_dialog::AgentSignInDialog;
use super::lightbox::render_image_lightbox;
use super::messages::{message_corner, render_message_list, shown_toasts};
use super::overlay_parts::{render_toasts, sync_toast_timers};
use super::remote_folder_picker::RemoteFolderPickerView;
use super::sign_in_dialog::SignInDialog;
use super::undo_notice::UndoNotice;
use super::walkthrough::WalkthroughOverlay;
use sage_gpui_core::walkthrough::ActiveWalkthrough;

pub(crate) struct OverlayHost {
    state: Entity<WorkbenchState>,
    onboarding_view: Entity<OnboardingView>,
    remote_folder_picker_view: Entity<RemoteFolderPickerView>,
    sign_in_dialog: Entity<SignInDialog>,
    agent_sign_in_dialog: Entity<AgentSignInDialog>,
    pub(super) walkthrough: WalkthroughOverlay,
    dialog_focus: FocusHandle,
    last_overlay: Option<ActiveOverlay>,
    toast_timers: HashMap<u64, Task<()>>,
    undo_notices: [UndoNotice; 2],
    _subscriptions: Vec<Subscription>,
}

impl OverlayHost {
    pub(crate) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let dialog_focus = cx.focus_handle();
        let onboarding_view =
            cx.new(|cx| OnboardingView::new(state.clone(), dialog_focus.clone(), window, cx));
        let remote_folder_picker_view =
            cx.new(|cx| RemoteFolderPickerView::new(state.clone(), window, cx));
        let sign_in_dialog = cx.new(|cx| SignInDialog::new(state.clone(), window, cx));
        let agent_sign_in_dialog = cx.new(|cx| AgentSignInDialog::new(state.clone(), window, cx));
        let walkthrough = WalkthroughOverlay::new(state.clone(), cx);
        let state_sub = cx.observe_in(&state, window, |this, _, window, cx| {
            this.sync_overlay(window, cx);
        });
        let dialog_sub = cx.on_focus_out(&dialog_focus, window, |this, _, window, cx| {
            let overlay = this.state.read(cx).overlay;
            if matches!(
                overlay,
                Some(ActiveOverlay::ConfirmQuit | ActiveOverlay::Onboarding)
            ) && !this.dialog_focus.contains_focused(window, cx)
            {
                window.focus(&this.dialog_focus, cx);
            }
        });
        let tour_focus_sub =
            cx.on_focus_out(&walkthrough.card_focus, window, |this, _, window, cx| {
                if this.state.read(cx).overlay.is_none() {
                    this.walkthrough.refocus_tour(window, cx);
                }
            });

        let undo_notices = UndoNotice::both(cx);
        let mut subscriptions = vec![state_sub, dialog_sub, tour_focus_sub];
        for notice in &undo_notices {
            subscriptions.push(cx.on_focus_in(&notice.focus, window, Self::sync_overlay));
            subscriptions.push(
                cx.on_focus_out(&notice.focus, window, |this, _, window, cx| {
                    this.sync_overlay(window, cx);
                }),
            );
        }

        cx.defer_in(window, |this, window, cx| {
            if this.walkthrough.sync(window, cx) {
                cx.notify();
            }
        });

        Self {
            state,
            onboarding_view,
            remote_folder_picker_view,
            sign_in_dialog,
            agent_sign_in_dialog,
            walkthrough,
            dialog_focus,
            last_overlay: None,
            toast_timers: HashMap::new(),
            undo_notices,
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn has_active_walkthrough(&self) -> bool {
        self.walkthrough.is_active()
    }

    pub(super) fn active_walkthrough(&self) -> Option<ActiveWalkthrough> {
        self.walkthrough.active()
    }

    pub(super) fn start_quick_tour(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.walkthrough.start_tour(window, cx);
        cx.notify();
    }

    pub(super) fn dismiss_walkthrough(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let dismissed = self.walkthrough.dismiss_active(window, cx);
        if dismissed {
            cx.notify();
        }
        dismissed
    }

    pub(super) fn end_typing_elsewhere(
        &mut self,
        _: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sign_in_dialog.read(cx).end_typing_elsewhere();
    }

    fn sync_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        super::close_guard::quit_once_everything_is_saved(&self.state, window, cx);
        let current = self.state.read(cx).overlay;
        if current != self.last_overlay {
            self.last_overlay = current;
            match current {
                Some(ActiveOverlay::Onboarding) => {
                    self.onboarding_view
                        .update(cx, |v, cx| v.start_over(window, cx));
                    window.focus(&self.dialog_focus, cx);
                }
                Some(ActiveOverlay::RemoteFolderPicker) => {
                    self.remote_folder_picker_view
                        .update(cx, |v, cx| v.open(window, cx));
                }
                Some(ActiveOverlay::ConfirmQuit) => window.focus(&self.dialog_focus, cx),
                _ => {}
            }
        }
        let _ = self.walkthrough.sync(window, cx);
        self.agent_sign_in_dialog
            .update(cx, |dialog, cx| dialog.sync(window, cx));
        self.sign_in_dialog
            .update(cx, |dialog, cx| dialog.sync(window, cx));
        sync_toast_timers(&mut self.toast_timers, &self.state, cx);
        for notice in &mut self.undo_notices {
            notice.sync(&self.state, window, cx);
        }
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
            ActiveOverlay::RemoteFolderPicker => {
                self.remote_folder_picker_view.clone().into_any_element()
            }
            ActiveOverlay::ConfirmQuit => {
                let s = self.state.read(cx);
                let active_terminals = if super::close_guard::confirm_quit_protects_terminals(cx) {
                    s.runtime.active_terminal_count()
                } else {
                    0
                };
                super::close_guard::render_confirm_quit_modal(
                    &self.state,
                    s.active_turn_count(),
                    active_terminals,
                    s.runtime.running_git_writers() > 0,
                    &s.unsaved_files(),
                    self.dialog_focus.clone(),
                    palette,
                )
                .into_any_element()
            }
            _ => return div().into_any_element(),
        };

        let centered = matches!(
            overlay,
            ActiveOverlay::ConfirmQuit | ActiveOverlay::RemoteFolderPicker
        );
        // S-012: dim the full window (including title bar and left rail) beneath modals.
        div()
            .id("overlay-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .when(centered, |d| d.items_center().py(px(16.0)))
            .when(!centered, |d| d.items_start().pt(px(72.0)))
            .bg(palette.dialog_shade())
            .when(overlay != ActiveOverlay::Onboarding, |backdrop| {
                backdrop.on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    if overlay == ActiveOverlay::ConfirmQuit {
                        super::close_guard::clear_pending_update_apply(cx);
                    }
                    backdrop_state.update(cx, |s, cx| s.close_overlay(cx));
                })
            })
            .child(card)
            .into_any_element()
    }
}

impl Render for OverlayHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = self.state.read(cx);
        let (overlay, lightbox, toasts) = (snap.overlay, snap.lightbox.clone(), shown_toasts(snap));
        let palette = snap.palette();
        let corner = message_corner(snap);

        let message_list = render_message_list(&self.state, palette, cx);
        let notices = self.undo_notices.iter().enumerate();
        let undo_notices: Vec<_> = notices
            .filter_map(|(index, notice)| {
                let on_hover = cx.listener(move |host, is_hovered, window, cx| {
                    host.undo_notices[index].is_hovered = *is_hovered;
                    host.sync_overlay(window, cx);
                });
                notice.render(&self.state, palette, on_hover, cx)
            })
            .collect();
        let has_toasts = !toasts.is_empty() || !undo_notices.is_empty();
        let sign_in = self
            .sign_in_dialog
            .update(cx, |dialog, cx| dialog.render(window, cx))
            .or_else(|| {
                self.agent_sign_in_dialog
                    .update(cx, |dialog, cx| dialog.render(window, cx))
            });
        let walkthrough = self.walkthrough.render(palette, window, cx);
        if overlay.is_none()
            && lightbox.is_none()
            && !has_toasts
            && message_list.is_none()
            && sign_in.is_none()
            && walkthrough.is_none()
        {
            return div().into_any_element();
        }
        let mut root = div().size_full().relative();
        if let Some(tour_or_tip) = walkthrough {
            root = root.child(tour_or_tip);
        }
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
                undo_notices,
                palette,
            ));
        }
        root.children(message_list)
            .children(sign_in)
            .into_any_element()
    }
}
