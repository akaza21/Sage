//! Slot wiring and state-observation glue for `WorkbenchView`.

use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Entity, IntoElement as _, Window};
use sage_domain::chat::WorkbenchWindowMode;

use crate::settings::EditorOptions;
use sage_gpui_chat::agent::ChatPane;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::titlebar_slot::{TitlebarSlots, notch_room};
use sage_gpui_editor::editor::{EditorChatSlot, EditorOptionsSlot, EditorViewSlots};

use super::shell_sig::ShellRenderSig;
use super::workbench_actions::FocusTransition;
use super::{EDITOR_SLEEP_DELAY, WorkbenchView, overview_actions};

pub(super) fn editor_view_slots(editor_chat: &Entity<ChatPane>) -> EditorViewSlots {
    let chat_render = editor_chat.clone();
    let chat_kb = editor_chat.clone();
    EditorViewSlots {
        chat: Some(EditorChatSlot {
            render: Rc::new(move |window, cx| ChatPane::render_cached(&chat_render, window, cx)),
            has_keyboard: Rc::new(move |window, cx| chat_kb.read(cx).has_keyboard(window, cx)),
        }),
        make_options: Rc::new(|state, window, cx| {
            let options = cx.new(|cx| EditorOptions::in_tab(state, window, cx));
            let focus = options.clone();
            EditorOptionsSlot {
                view: options.into(),
                focus_search: Rc::new(move |window, cx| {
                    focus.update(cx, |settings, cx| settings.focus_search(window, cx));
                }),
            }
        }),
    }
}

impl WorkbenchView {
    pub(super) fn titlebar_slots(&self, window: &Window, cx: &App) -> TitlebarSlots {
        let notch = self.notch.clone();
        let snap = self.state.read(cx);
        TitlebarSlots {
            state: self.state.clone(),
            editor_menus: self.editor_menus.clone().into_any_element(),
            buttons: self.titlebar_buttons.clone(),
            room: notch_room(snap, &self.titlebar_buttons, window),
            notch_count: self.notch.read(cx).count(),
            on_buttons_changed: Rc::new(move |window, cx| {
                let notch = notch.clone();
                window.defer(cx, move |_, cx| notch.update(cx, |_, cx| cx.notify()));
            }),
        }
    }

    pub(super) fn on_state_observed(
        &mut self,
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (focus, overview_chat, proj_rev, tray_turn_sig, next_shell_sig, popover_sig, mode) = {
            let snap = state.read(cx);
            (
                FocusTransition::capture(snap),
                (snap.window_mode == WorkbenchWindowMode::Agent)
                    .then(|| snap.active_chat_id.clone())
                    .flatten(),
                snap.projection_revision,
                (
                    snap.projection_revision,
                    snap.rail_revision,
                    snap.pending_send_turns.len(),
                ),
                ShellRenderSig::capture(snap),
                sage_gpui_core::popover::PopoverContextSig::capture(snap),
                snap.window_mode,
            )
        };
        if self.last_window_mode != mode {
            if mode == WorkbenchWindowMode::Editor {
                self.editor_sleep_task = None;
            } else if self.last_window_mode == WorkbenchWindowMode::Editor {
                self.editor_sleep_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(EDITOR_SLEEP_DELAY).await;
                    let _ = this.update(cx, |shell, cx| {
                        shell.editor_sleep_task = None;
                        if shell.state.read(cx).window_mode != WorkbenchWindowMode::Editor {
                            shell
                                .editor_view
                                .update(cx, |e, cx| e.sleep_clean_views(cx));
                        }
                    });
                }));
            }
            self.last_window_mode = mode;
        }
        sage_gpui_core::popover::PopoverDismissRegistry::sync_context(popover_sig, cx);
        self.show_active_turns_in_tray(tray_turn_sig, cx);
        if overview_chat.is_some()
            && (self.last_overview_chat_id != overview_chat
                || self.last_overview_proj_rev != proj_rev)
        {
            overview_actions::refresh_overview_terminals(&state, cx);
            self.last_overview_proj_rev = proj_rev;
        }
        self.sync_focus_transitions(focus, window, cx);
        self.last_overview_chat_id = overview_chat;
        if self.last_shell_sig != next_shell_sig {
            self.last_shell_sig = next_shell_sig;
            cx.notify();
        }
    }
}

/// Schedules a debounced (`WINDOW_PLACEMENT_DEBOUNCE_MS`) off-UI-thread placement write (`S-89`),
/// coalescing rapid window move/resize bursts into a single SQLite write.
pub(super) fn schedule_debounced_window_placement(
    view: &mut WorkbenchView,
    window: &Window,
    cx: &mut Context<WorkbenchView>,
) {
    let Some(placement) = super::window_placement::capture_window_placement(window) else {
        return;
    };
    if view.last_window_placement.replace(placement) == Some(placement) {
        return;
    }
    let runtime = view.state.read(cx).runtime.clone();
    view.window_placement_save_task = Some(cx.background_spawn({
        let timer = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(
                super::window_placement::WINDOW_PLACEMENT_DEBOUNCE_MS,
            ));
        async move {
            timer.await;
            let _ = runtime.settings().set_window_placement(placement);
        }
    }));
}
