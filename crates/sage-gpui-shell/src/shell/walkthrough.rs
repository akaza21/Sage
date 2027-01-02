//! Shell controller for the 3-stop initial Quick Tour and moment-of-need contextual tips.

mod parts;
mod render;

use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;

use gpui::{App, Context, Entity, FocusHandle, KeyDownEvent, Window};
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui_core::state::{ActiveOverlay, EditorTabKind, SurfacePage, WorkbenchState};
use sage_gpui_core::walkthrough::{
    ActiveWalkthrough, ContextualTip, WalkthroughRect, WalkthroughStop,
};

use super::overlays::OverlayHost;

pub(super) struct WalkthroughOverlay {
    state: Entity<WorkbenchState>,
    active: Option<ActiveWalkthrough>,
    started_already_onboarded: bool,
    saw_onboarding_overlay: bool,
    walkthrough_completed: bool,
    dismissed_tips: BTreeSet<String>,
    snap_next_frame: bool,
    last_viewport: Option<(i32, i32)>,
    drawn_spot: Rc<Cell<WalkthroughRect>>,
    drawn_card: Rc<Cell<(f32, f32)>>,
    pub(super) card_focus: FocusHandle,
    skip_focus: FocusHandle,
    back_focus: FocusHandle,
    secondary_focus: FocusHandle,
    primary_focus: FocusHandle,
    prior_focus: Option<FocusHandle>,
}

impl WalkthroughOverlay {
    pub(super) fn new(state: Entity<WorkbenchState>, cx: &mut Context<OverlayHost>) -> Self {
        let snap = state.read(cx);
        let settings = snap.runtime.settings();
        let started_already_onboarded = snap.onboarding_completed;
        let saw_onboarding_overlay = snap.overlay == Some(ActiveOverlay::Onboarding);
        let walkthrough_completed = settings.walkthrough_completed().unwrap_or(false);
        let dismissed_tips = settings.dismissed_walkthrough_tips().unwrap_or_default();
        let zero_spot = WalkthroughRect {
            left: 0.0,
            top: 0.0,
            width: 0.0,
            height: 0.0,
        };
        Self {
            state,
            active: None,
            started_already_onboarded,
            saw_onboarding_overlay,
            walkthrough_completed,
            dismissed_tips,
            snap_next_frame: true,
            last_viewport: None,
            drawn_spot: Rc::new(Cell::new(zero_spot)),
            drawn_card: Rc::new(Cell::new((0.0, 0.0))),
            card_focus: cx.focus_handle().tab_stop(false),
            skip_focus: cx.focus_handle().tab_stop(true),
            back_focus: cx.focus_handle().tab_stop(true),
            secondary_focus: cx.focus_handle().tab_stop(true),
            primary_focus: cx.focus_handle().tab_stop(true),
            prior_focus: None,
        }
    }

    pub(super) fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub(super) fn is_tour_active(&self) -> bool {
        self.active.is_some_and(ActiveWalkthrough::is_tour)
    }

    pub(super) fn active(&self) -> Option<ActiveWalkthrough> {
        self.active
    }

    pub(super) fn contains_focused(&self, window: &Window, cx: &App) -> bool {
        self.card_focus.contains_focused(window, cx)
            || [
                &self.card_focus,
                &self.skip_focus,
                &self.back_focus,
                &self.secondary_focus,
                &self.primary_focus,
            ]
            .into_iter()
            .any(|h| h.is_focused(window))
    }

    pub(super) fn refocus_tour(&self, window: &mut Window, cx: &mut App) {
        if self.is_tour_active() && !self.contains_focused(window, cx) {
            window.focus(&self.primary_focus, cx);
        }
    }

    /// Starts (or replays) the 3-stop Quick Tour from Step 1 on `Surface -> Now`.
    pub(super) fn start_tour(&mut self, window: &mut Window, cx: &mut App) {
        let overlay = self.state.read(cx).overlay;
        if overlay == Some(ActiveOverlay::ConfirmQuit) {
            return;
        }
        let needs_nav = {
            let s = self.state.read(cx);
            s.window_mode != WorkbenchWindowMode::Surface
                || s.surface_page != SurfacePage::Now
                || s.overlay.is_some()
        };
        if needs_nav {
            self.state.update(cx, |s, cx| {
                s.overlay.take_if(|o| *o != ActiveOverlay::ConfirmQuit);
                if s.window_mode != WorkbenchWindowMode::Surface {
                    s.set_window_mode(WorkbenchWindowMode::Surface, cx);
                }
                if s.surface_page != SurfacePage::Now {
                    s.open_surface_page(SurfacePage::Now, cx);
                }
            });
        }
        self.open(
            ActiveWalkthrough::Tour(WalkthroughStop::LevelSwitch),
            window,
            cx,
        );
    }

    pub(super) fn next_step(&mut self, window: &mut Window, cx: &mut App) -> bool {
        let Some(ActiveWalkthrough::Tour(stop)) = self.active else {
            return false;
        };
        let Some(next) = stop.next() else {
            return false;
        };
        self.active = Some(ActiveWalkthrough::Tour(next));
        self.snap_next_frame = false;
        window.focus(&self.primary_focus, cx);
        true
    }

    pub(super) fn prev_step(&mut self, window: &mut Window, cx: &mut App) -> bool {
        let Some(ActiveWalkthrough::Tour(stop)) = self.active else {
            return false;
        };
        let Some(prev) = stop.prev() else {
            return false;
        };
        self.active = Some(ActiveWalkthrough::Tour(prev));
        self.snap_next_frame = false;
        if prev.prev().is_none() && self.back_focus.is_focused(window) {
            window.focus(&self.primary_focus, cx);
        }
        true
    }

    pub(super) fn activate_primary(&mut self, window: &mut Window, cx: &mut App) -> bool {
        match self.active {
            Some(ActiveWalkthrough::Tour(_)) => {
                if !self.next_step(window, cx) {
                    self.complete_or_skip_tour(window, cx);
                }
                true
            }
            Some(ActiveWalkthrough::Tip(_)) => self.dismiss_tip(window, cx),
            None => false,
        }
    }

    pub(super) fn complete_or_skip_tour(&mut self, window: &mut Window, cx: &mut App) -> bool {
        if !self.is_tour_active() {
            return false;
        }
        self.walkthrough_completed = true;
        let _ = self
            .state
            .read(cx)
            .runtime
            .settings()
            .set_walkthrough_completed(true);
        self.active = None;
        self.restore_focus(true, window, cx);
        true
    }

    pub(super) fn dismiss_tip(&mut self, window: &mut Window, cx: &mut App) -> bool {
        let Some(ActiveWalkthrough::Tip(tip)) = self.active else {
            return false;
        };
        let had_focus = self.contains_focused(window, cx);
        self.persist_dismissed_tip(tip, cx);
        self.active = None;
        self.restore_focus(had_focus, window, cx);
        true
    }

    pub(super) fn run_tip_secondary_action(&mut self, _window: &mut Window, cx: &mut App) -> bool {
        if self.active != Some(ActiveWalkthrough::Tip(ContextualTip::ChangesMovedToEditor)) {
            return false;
        }
        self.persist_dismissed_tip(ContextualTip::ChangesMovedToEditor, cx);
        self.active = None;
        self.prior_focus = None;
        self.state.update(cx, |s, cx| {
            s.set_window_mode(WorkbenchWindowMode::Editor, cx);
        });
        true
    }

    pub(super) fn dismiss_active(&mut self, window: &mut Window, cx: &mut App) -> bool {
        match self.active {
            Some(ActiveWalkthrough::Tour(_)) => self.complete_or_skip_tour(window, cx),
            Some(ActiveWalkthrough::Tip(_)) => self.dismiss_tip(window, cx),
            None => false,
        }
    }

    /// Synchronizes auto-launch and contextual tip triggers against `WorkbenchState`.
    pub(super) fn sync(&mut self, window: &mut Window, cx: &mut App) -> bool {
        let (overlay, blocked, onboarding_done, mode, in_diff_review) = {
            let s = self.state.read(cx);
            let blocked = s.overlay.is_some_and(|o| !o.is_in_notch())
                || s.lightbox.is_some()
                || s.is_signing_in();
            (
                s.overlay,
                blocked,
                s.onboarding_completed,
                s.window_mode,
                is_diff_or_review_active(s),
            )
        };
        if overlay == Some(ActiveOverlay::Onboarding) {
            self.saw_onboarding_overlay = true;
        }
        if blocked {
            return self.hide_without_dismissing(window, cx);
        }
        if self.saw_onboarding_overlay && overlay.is_none() && onboarding_done {
            self.saw_onboarding_overlay = false;
            if !self.started_already_onboarded {
                self.persist_dismissed_tip(ContextualTip::ChangesMovedToEditor, cx);
            }
            if !self.walkthrough_completed {
                self.start_tour(window, cx);
                return true;
            }
        }
        if self.is_tour_active() {
            return false;
        }
        let show_migration = self.started_already_onboarded && mode == WorkbenchWindowMode::Agent;
        if self.sync_tip(
            ContextualTip::ChangesMovedToEditor,
            show_migration,
            window,
            cx,
        ) {
            return true;
        }
        self.sync_tip(ContextualTip::FirstDiffReview, in_diff_review, window, cx)
    }

    pub(super) fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let Some(active) = self.active else {
            return false;
        };
        if !active.is_tour() && !self.contains_focused(window, cx) {
            return false;
        }
        let mods = &event.keystroke.modifiers;
        let no_cmd = !mods.control && !mods.alt && !mods.platform && !mods.function;
        let plain = no_cmd && !mods.shift;
        match event.keystroke.key.as_str() {
            "escape" if plain => self.dismiss_active(window, cx),
            "tab" if no_cmd => self.cycle_focus(mods.shift, window, cx),
            "right" if plain && active.is_tour() => {
                let _ = self.next_step(window, cx);
                true
            }
            "left" if plain && active.is_tour() => {
                let _ = self.prev_step(window, cx);
                true
            }
            "enter" | "space" if plain => self.activate_focused_control(window, cx),
            _ => false,
        }
    }

    fn sync_tip(
        &mut self,
        tip: ContextualTip,
        condition_met: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        if condition_met {
            if self.active.is_none() && !self.dismissed_tips.contains(tip.id()) {
                self.open(ActiveWalkthrough::Tip(tip), window, cx);
                return true;
            }
        } else if self.active == Some(ActiveWalkthrough::Tip(tip)) {
            return self.hide_without_dismissing(window, cx);
        }
        false
    }

    fn open(&mut self, item: ActiveWalkthrough, window: &mut Window, cx: &mut App) {
        if item.is_tour() {
            if self.active.is_none() {
                self.prior_focus = window.focused(cx);
            }
            self.active = Some(item);
            self.snap_next_frame = true;
            window.focus(&self.primary_focus, cx);
        } else {
            self.active = Some(item);
            self.snap_next_frame = true;
        }
    }

    fn focus_stops(&self) -> Vec<&FocusHandle> {
        match self.active {
            Some(ActiveWalkthrough::Tour(stop)) => {
                let mut stops = vec![&self.skip_focus];
                if stop.prev().is_some() {
                    stops.push(&self.back_focus);
                }
                stops.push(&self.primary_focus);
                stops
            }
            Some(ActiveWalkthrough::Tip(tip)) => {
                let mut stops = Vec::with_capacity(2);
                if tip.secondary_action_label().is_some() {
                    stops.push(&self.secondary_focus);
                }
                stops.push(&self.primary_focus);
                stops
            }
            None => Vec::new(),
        }
    }

    fn cycle_focus(&self, backwards: bool, window: &mut Window, cx: &mut App) -> bool {
        let stops = self.focus_stops();
        if stops.is_empty() {
            return false;
        }
        let current = stops.iter().position(|h| h.is_focused(window));
        let next = match (current, backwards) {
            (Some(i), false) => (i + 1) % stops.len(),
            (Some(i), true) => (i + stops.len() - 1) % stops.len(),
            (None, false) => 0,
            (None, true) => stops.len() - 1,
        };
        window.focus(stops[next], cx);
        true
    }

    fn activate_focused_control(&mut self, window: &mut Window, cx: &mut App) -> bool {
        if self.skip_focus.is_focused(window) {
            self.complete_or_skip_tour(window, cx)
        } else if self.back_focus.is_focused(window) {
            self.prev_step(window, cx)
        } else if self.secondary_focus.is_focused(window) {
            self.run_tip_secondary_action(window, cx)
        } else {
            self.activate_primary(window, cx)
        }
    }

    fn hide_without_dismissing(&mut self, window: &mut Window, cx: &mut App) -> bool {
        if self.active.is_none() {
            return false;
        }
        let had_focus = self.contains_focused(window, cx);
        self.active = None;
        self.restore_focus(had_focus, window, cx);
        true
    }

    fn restore_focus(&mut self, should_restore: bool, window: &mut Window, cx: &mut App) {
        let prior = self.prior_focus.take();
        if should_restore
            && let Some(target) = prior.or_else(|| self.state.read(cx).root_focus_handle.clone())
        {
            window.focus(&target, cx);
        }
    }

    fn persist_dismissed_tip(&mut self, tip: ContextualTip, cx: &App) {
        if self.dismissed_tips.insert(tip.id().to_owned()) {
            let _ = self
                .state
                .read(cx)
                .runtime
                .settings()
                .dismiss_walkthrough_tip(tip.id());
        }
    }
}

fn is_diff_or_review_active(s: &WorkbenchState) -> bool {
    if s.window_mode != WorkbenchWindowMode::Editor {
        return false;
    }
    if s.editor_review.session.is_some() {
        return true;
    }
    s.active_editor_tab_id
        .as_deref()
        .and_then(|id| s.editor_tabs.iter().find(|t| t.id == id))
        .is_some_and(|t| {
            matches!(
                t.kind,
                EditorTabKind::Diff { .. } | EditorTabKind::Review { .. }
            )
        })
}
