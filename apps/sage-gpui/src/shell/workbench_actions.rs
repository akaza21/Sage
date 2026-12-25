//! Keyboard and global workbench action handlers for `WorkbenchView`.

use gpui::{App, Context, Entity, FocusHandle, Focusable as _, KeyDownEvent, Subscription, Window};
use sage_domain::chat::WorkbenchWindowMode;

use super::WorkbenchView;
use super::keybindings::{DismissOverlay, FindInChat, NewChat, ToggleRightPane, ToggleSidebar};
use crate::state::{ActiveOverlay, RightPaneLens, WorkbenchState};

/// Dismisses floating popovers on window deactivation and closes the image/diagram lightbox
/// unless a Sage-owned native dialog (such as a PNG/SVG save prompt) caused the blur (`T3`).
pub fn handle_window_blur(state: &Entity<WorkbenchState>, cx: &mut App) {
    state.update(cx, |state, _| state.repo_window_focus(false));
    crate::popover::PopoverDismissRegistry::dismiss_all(cx);
    if crate::native_dialog::active_native_dialog_count() == 0 {
        state.update(cx, |s, cx| {
            let _ = s.close_lightbox(cx);
        });
    }
}

/// On window focus, revalidates Git state spawn-free, runs the metadata-only harness binary
/// check in the background and quietly says which agent changed; running chats keep their session
/// until restarted (`H4`).
pub fn handle_window_focus(state: &Entity<WorkbenchState>, cx: &mut App) {
    state.update(cx, |state, cx| {
        state.repo_window_focus(true);
        for chat_id in state.chats_on_screen() {
            state.drop_turn_notice(&chat_id);
        }
        cx.notify();
    });
    let (runtime, state) = (state.read(cx).runtime.clone(), state.downgrade());
    cx.spawn(async move |cx| {
        let notices = cx
            .background_executor()
            .spawn(async move { runtime.recheck_harness_binaries() })
            .await;
        let _ = state.update(cx, |state, cx| {
            for notice in notices {
                state.push_toast(notice, false);
                cx.notify();
            }
        });
    })
    .detach();
}

pub(super) fn note_typed_keys(
    state: &Entity<WorkbenchState>,
    window: &Window,
    cx: &mut App,
) -> Subscription {
    let (state, typed_in) = (state.downgrade(), window.window_handle());
    cx.intercept_keystrokes(move |event, window, cx| {
        if window.window_handle() == typed_in {
            let now = cx.background_executor().now();
            let _ = state.update(cx, |s, _| {
                s.open_requests.numbers.note(&event.keystroke, now);
            });
        }
    })
}

pub(super) fn focus_tracks_terminal_open(s: &WorkbenchState) -> bool {
    s.terminal_open
        || (s.window_mode == WorkbenchWindowMode::Agent
            && s.right_pane_open
            && s.right_pane_lens == RightPaneLens::Terminal)
}

pub(super) struct FocusTransition {
    pub overlay: Option<ActiveOverlay>,
    pub terminal_open: bool,
    pub chat_find_open: bool,
    pub lightbox_open: bool,
    pub mode: WorkbenchWindowMode,
    pub composer_focus_seq: u64,
    pub settings_open: bool,
}

impl WorkbenchView {
    /// Exposes the root workbench focus handle (used by contract tests).
    pub fn focus_handle(&self) -> FocusHandle {
        self.focus_handle.clone()
    }

    /// Exposes the terminal dock focus handle (used by contract tests).
    pub fn terminal_focus_handle(&self, cx: &App) -> FocusHandle {
        self.terminal_dock.read(cx).focus_handle()
    }

    pub fn composer_snapshot(
        &self,
        secondary: bool,
        cx: &App,
    ) -> (FocusHandle, String, bool, bool) {
        self.agent_view.read(cx).composer_snapshot(secondary, cx)
    }

    pub fn primary_composer_textarea(
        &self,
        cx: &App,
    ) -> Entity<gpui_component::input::TextareaState> {
        self.agent_view.read(cx).primary_composer_textarea(cx)
    }

    pub(super) fn on_dismiss(
        &mut self,
        _: &DismissOverlay,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if crate::popover::PopoverDismissRegistry::dismiss_all(cx) {
            self.restore_focus_after_popover(window, cx);
            return;
        }
        let snap = self.state.read(cx);
        let covered = snap.overlay.is_some() || snap.lightbox.is_some();
        let in_settings = snap.settings_page_open();
        if !covered && self.notch.update(cx, |notch, cx| notch.dismiss(window, cx)) {
            return;
        }
        if !covered
            && in_settings
            && self
                .surface_view
                .update(cx, |surface, cx| surface.close_open_settings_part(cx))
        {
            window.focus(&self.focus_handle, cx);
            return;
        }
        let closed = self.state.update(cx, |s, cx| {
            if s.close_lightbox(cx) {
                return true;
            }
            if s.overlay == Some(ActiveOverlay::Onboarding) {
                s.complete_onboarding(cx);
                return true;
            }
            if s.overlay.take().is_some() {
                cx.notify();
                return true;
            }
            if s.window_mode == WorkbenchWindowMode::Agent && s.pop_subagent_transcript(cx) {
                return true;
            }
            if s.settings_page_open() {
                if s.can_navigate_back() {
                    s.navigate_back(cx);
                } else {
                    s.set_window_mode(WorkbenchWindowMode::Agent, cx);
                }
                return true;
            }
            if s.chat_find_open {
                s.chat_find_open = false;
                cx.notify();
                return true;
            }
            false
        });
        if !closed && !self.leave_side_bar(window, cx) {
            cx.propagate();
        }
    }

    pub(super) fn on_workbench_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mods = &event.keystroke.modifiers;
        let plain = !mods.control && !mods.alt && !mods.platform && !mods.function;
        if plain && self.state.read(cx).lightbox.is_some() {
            let delta = match event.keystroke.key.as_str() {
                "left" => -1,
                "right" => 1,
                _ => return,
            };
            self.state.update(cx, |s, cx| s.step_lightbox(delta, cx));
            cx.stop_propagation();
        }
    }

    pub(super) fn on_toggle_sidebar(
        &mut self,
        _: &ToggleSidebar,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |s, cx| s.toggle_sidebar(cx));
    }

    pub(super) fn on_toggle_overview(
        &mut self,
        _: &super::ToggleOverview,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |s, cx| s.toggle_overview(cx));
    }

    pub(super) fn on_toggle_right_pane(
        &mut self,
        _: &ToggleRightPane,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |s, cx| s.toggle_right_side(cx));
    }

    pub(super) fn on_new_chat(&mut self, _: &NewChat, _: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.create_projectless_new_chat(cx);
        });
    }

    pub(super) fn on_find_in_chat(
        &mut self,
        _: &FindInChat,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handled = self.state.update(cx, |s, cx| {
            if s.window_mode == WorkbenchWindowMode::Agent || s.shows_editor_chat() {
                s.chat_find_open = !s.chat_find_open;
                cx.notify();
                true
            } else {
                false
            }
        });
        if !handled {
            cx.propagate();
        }
    }

    pub(super) fn open_overlay(&mut self, target: ActiveOverlay, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.overlay = Some(target);
            cx.notify();
        });
    }

    pub(super) fn schedule_focus_active_composer(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.defer_in(window, |this, window, cx| {
            let s = this.state.read(cx);
            if s.overlay.is_some() || s.lightbox.is_some() {
                return;
            }
            if let Some(composer) = this.shown_composer(cx) {
                window.focus(&composer, cx);
            }
        });
    }

    pub(super) fn shown_composer(&self, cx: &App) -> Option<FocusHandle> {
        let s = self.state.read(cx);
        if s.shows_editor_chat() {
            Some(self.editor_view.read(cx).chat_composer_focus(cx))
        } else if s.window_mode == WorkbenchWindowMode::Agent {
            let composer = self.agent_view.read(cx).active_composer_textarea(cx);
            Some(composer.focus_handle(cx))
        } else {
            None
        }
    }

    pub(super) fn restore_focus_after_popover(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.defer_fallback_focus(true, window, cx);
    }

    pub(super) fn ensure_fallback_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let composer_detached = !self.state.read(cx).subagent_stack.is_empty() && {
            let ta_focus = self
                .agent_view
                .read(cx)
                .active_composer_textarea(cx)
                .focus_handle(cx);
            window.focused(cx).as_ref() == Some(&ta_focus)
        };
        if window.focused(cx).is_none() || composer_detached {
            self.defer_fallback_focus(false, window, cx);
        }
    }

    fn defer_fallback_focus(
        &self,
        allow_composer_when_terminal_open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let agent = self.agent_view.clone();
        let root_focus = self.focus_handle.clone();
        let state = self.state.clone();
        window.defer(cx, move |window, cx| {
            let subagent_active = !state.read(cx).subagent_stack.is_empty();
            let composer_detached = subagent_active && {
                let ta_focus = agent.read(cx).active_composer_textarea(cx).focus_handle(cx);
                window.focused(cx).as_ref() == Some(&ta_focus)
            };
            if window.focused(cx).is_none() || composer_detached {
                let to_composer = {
                    let s = state.read(cx);
                    s.window_mode == WorkbenchWindowMode::Agent
                        && s.overlay.is_none()
                        && s.lightbox.is_none()
                        && !s.chat_find_open
                        && !(s.right_pane_open && s.right_pane_expanded)
                        && !subagent_active
                        && (allow_composer_when_terminal_open || !focus_tracks_terminal_open(s))
                };
                if to_composer {
                    let ta = agent.read(cx).active_composer_textarea(cx);
                    ta.update(cx, |st, cx| st.focus(window, cx));
                } else {
                    window.focus(&root_focus, cx);
                }
            }
        });
    }

    pub(super) fn sync_focus_transitions(
        &mut self,
        tr: FocusTransition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let FocusTransition {
            overlay,
            terminal_open,
            chat_find_open,
            lightbox_open,
            mode,
            composer_focus_seq,
            settings_open,
        } = tr;
        let mode_changed = self.last_mode != mode;
        let terminal_closed = self.was_terminal_open && !terminal_open;
        let find_closed = self.was_chat_find_open && !chat_find_open;
        let lightbox_opened = !self.was_lightbox_open && lightbox_open;
        let overlay_opened = self.last_overlay.is_none() && overlay.is_some();
        let overlay_closed = self.last_overlay.is_some() && overlay.is_none();
        let settings_toggled = self.was_settings_open != settings_open;
        if lightbox_opened {
            window.focus(&self.focus_handle, cx);
        }
        if !self.was_terminal_open && terminal_open {
            self.focus_before_terminal = if self.last_overlay.is_some() {
                self.saved_focus.clone()
            } else {
                window.focused(cx)
            };
        }
        if overlay_opened {
            self.notch
                .update(cx, |notch, cx| notch.give_focus_back(window, cx));
            self.saved_focus = window.focused(cx);
        }
        if find_closed && overlay.is_some() {
            self.saved_focus = None;
        }
        if mode_changed || settings_toggled {
            let before = self.saved_focus.take();
            let restored = if settings_open {
                self.focus_before_settings = before
                    .or_else(|| window.focused(cx))
                    .map(|handle| (self.last_mode, handle));
                None
            } else {
                if self.last_mode == WorkbenchWindowMode::Editor {
                    let keyboard = before.or_else(|| window.focused(cx));
                    self.remember_editor_place(keyboard, cx);
                }
                self.focus_before_settings
                    .take()
                    .and_then(|(level, handle)| (level == mode).then_some(handle))
                    .or_else(|| {
                        (mode == WorkbenchWindowMode::Editor)
                            .then(|| self.take_editor_place(cx))
                            .flatten()
                    })
            };
            if overlay.is_none() {
                self.focus_saved_or_root(restored, terminal_open, window, cx);
            }
        } else if overlay_closed {
            let saved = self.saved_focus.take();
            self.focus_saved_or_root(saved, terminal_open, window, cx);
        } else if terminal_closed {
            if self.terminal_dock.read(cx).has_focus(window, cx) || window.focused(cx).is_none() {
                self.restore_focus_before_terminal(window, cx);
            }
        } else if find_closed && overlay.is_none() {
            window.focus(&self.focus_handle, cx);
        }
        if composer_focus_seq != self.last_composer_focus_seq {
            self.last_composer_focus_seq = composer_focus_seq;
            if mode != WorkbenchWindowMode::Surface && overlay.is_none() && !lightbox_open {
                self.schedule_focus_active_composer(window, cx);
            }
        }
        if self.was_lightbox_open && !lightbox_open {
            self.give_keyboard_to_editor(window, cx);
        }
        self.was_terminal_open = terminal_open;
        self.was_chat_find_open = chat_find_open;
        self.was_lightbox_open = lightbox_open;
        self.last_overlay = overlay;
        self.last_mode = mode;
        self.was_settings_open = settings_open;
    }

    fn focus_saved_or_root(
        &mut self,
        saved: Option<FocusHandle>,
        terminal_open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = saved.unwrap_or_else(|| self.focus_handle.clone());
        if !terminal_open && self.terminal_dock.read(cx).is_focus_handle(&target, cx) {
            self.restore_focus_before_terminal(window, cx);
        } else {
            window.focus(&target, cx);
        }
    }
}
