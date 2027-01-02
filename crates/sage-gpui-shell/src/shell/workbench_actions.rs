//! Keyboard and global workbench action handlers for `WorkbenchView`.

use gpui::{App, Context, Entity, FocusHandle, Focusable as _, KeyDownEvent, Subscription, Window};
use sage_domain::chat::WorkbenchWindowMode;

use super::WorkbenchView;
use super::keybindings::DismissOverlay;
use sage_gpui_chat::agent::ChatPane;
use sage_gpui_core::state::{ActiveOverlay, RightPaneLens, WorkbenchState};

/// Dismisses floating popovers on window deactivation and closes the image/diagram lightbox
/// unless a Sage-owned native dialog (such as a PNG/SVG save prompt) caused the blur (`T3`).
pub fn handle_window_blur(state: &Entity<WorkbenchState>, cx: &mut App) {
    state.update(cx, |state, _| state.repo_window_focus(false));
    sage_gpui_core::popover::PopoverDismissRegistry::dismiss_all(cx);
    if sage_gpui_core::native_dialog::active_native_dialog_count() == 0 {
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
        state.hurry_remote_connections(cx);
        state.find_missing_folders(cx);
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

#[derive(Clone, Copy)]
pub(super) struct FocusTransition {
    pub overlay: Option<ActiveOverlay>,
    pub terminal_open: bool,
    pub chat_find_open: bool,
    pub lightbox_open: bool,
    pub mode: WorkbenchWindowMode,
    pub composer_focus_seq: u64,
    pub settings_open: bool,
}

impl FocusTransition {
    pub(super) fn capture(s: &WorkbenchState) -> Self {
        Self {
            overlay: s.overlay,
            terminal_open: focus_tracks_terminal_open(s),
            chat_find_open: s.chat_find_open,
            lightbox_open: s.lightbox.is_some(),
            mode: s.window_mode,
            composer_focus_seq: s.composer_focus_seq,
            settings_open: s.settings_page_open(),
        }
    }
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
        if sage_gpui_core::popover::PopoverDismissRegistry::dismiss_all(cx) {
            self.restore_focus_after_popover(window, cx);
            return;
        }
        let snap = self.state.read(cx);
        let covered = snap.is_covered();
        let in_settings = snap.settings_page_open();
        if !covered && self.notch.update(cx, |notch, cx| notch.dismiss(window, cx)) {
            return;
        }
        if !covered
            && in_settings
            && self.surface_view.update(cx, |surface, cx| {
                surface.close_open_settings_part(window, cx)
            })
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
            if let Some(prev) = s.overlay.take() {
                if prev == ActiveOverlay::ConfirmQuit {
                    super::close_guard::clear_pending_update_apply(cx);
                }
                cx.notify();
                return true;
            }
            if s.window_mode == WorkbenchWindowMode::Agent && s.pop_subagent_transcript(cx) {
                return true;
            }
            if s.settings_page_open() {
                s.return_from_settings(cx);
                return true;
            }
            if s.chat_find_open {
                s.chat_find_open = false;
                cx.notify();
                return true;
            }
            if s.return_from_new_thread_if_empty(cx) {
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

    pub(super) fn schedule_focus_active_composer(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.defer_in(window, |this, window, cx| {
            let s = this.state.read(cx);
            if s.is_covered() {
                return;
            }
            if let Some(composer) = this.shown_composer(cx) {
                window.focus(&composer, cx);
            }
        });
    }

    pub(super) fn shown_chat(&self, cx: &App) -> Option<Entity<ChatPane>> {
        let s = self.state.read(cx);
        if s.shows_editor_chat() {
            Some(self.editor_chat.clone())
        } else if s.window_mode == WorkbenchWindowMode::Agent {
            Some(self.agent_view.read(cx).active_pane(cx).clone())
        } else {
            None
        }
    }

    pub(super) fn shown_composer(&self, cx: &App) -> Option<FocusHandle> {
        Some(self.shown_chat(cx)?.read(cx).composer_focus(cx))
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
                        && !s.is_covered()
                        && !s.chat_find_open
                        && !s.right_pane_covers_chat()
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
        let last = std::mem::replace(&mut self.last_focus, tr);
        let mode_changed = last.mode != mode;
        let terminal_closed = last.terminal_open && !terminal_open;
        let find_closed = last.chat_find_open && !chat_find_open;
        let lightbox_opened = !last.lightbox_open && lightbox_open;
        let overlay_opened = last.overlay.is_none() && overlay.is_some();
        let overlay_closed = last.overlay.is_some() && overlay.is_none();
        let settings_toggled = last.settings_open != settings_open;
        if lightbox_opened {
            window.focus(&self.focus_handle, cx);
        }
        if !last.terminal_open && terminal_open {
            self.focus_before_terminal = if last.overlay.is_some() {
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
        if mode_changed {
            self.notch.update(cx, |notch, cx| notch.dismiss(window, cx));
        }
        if self.state.read(cx).is_signing_in() {
            return;
        }
        if mode_changed || settings_toggled {
            let keep_toggle_focus = cx
                .try_global::<sage_gpui_core::titlebar_slot::KeepModeToggleFocus>()
                .is_some_and(|flag| flag.0);
            if keep_toggle_focus {
                cx.set_global(sage_gpui_core::titlebar_slot::KeepModeToggleFocus(false));
                return;
            }
            let before = self.saved_focus.take();
            let restored = if settings_open {
                self.focus_before_settings = before
                    .or_else(|| window.focused(cx))
                    .map(|handle| (last.mode, handle));
                None
            } else {
                if mode_changed {
                    let keyboard = before.or_else(|| window.focused(cx));
                    self.remember_place(last.mode, keyboard, cx);
                }
                let left = self.left_place(mode, cx);
                self.focus_before_settings
                    .take()
                    .and_then(|(level, handle)| (level == mode).then_some(handle))
                    .or_else(|| self.request_to_focus(left.as_ref(), cx))
                    .or(left)
                    .or_else(|| self.usual_place(cx))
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
            let place = self.usual_place(cx);
            window.focus(&place.unwrap_or_else(|| self.focus_handle.clone()), cx);
        }
        if composer_focus_seq != last.composer_focus_seq
            && mode != WorkbenchWindowMode::Surface
            && !self.state.read(cx).is_covered()
        {
            self.schedule_focus_active_composer(window, cx);
        }
        if last.lightbox_open && !lightbox_open {
            self.give_keyboard_to_editor(window, cx);
        }
    }
}
