//! Capability-driven per-message Fork / Rewind / Retry actions (`H1`, `O4`, `P1-2`, `CC6`).
//!
//! Driven by `RewindCapability` (zero harness-name branching); unsupported Fork is disabled, Rewind hidden.

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::Button;
use gpui_component::{Disableable as _, IconName, Placement, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::intent::{RewindCapability, RewindTargets};
use sage_acp_protocol::lifecycle::TurnState;

use super::ChatPane;
use crate::state::{SentPrompt, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::ghost_icon_button;

/// Inputs used to derive valid per-turn message actions strictly from declared capability.
#[derive(Debug, Clone, Copy)]
pub struct TurnActionInput {
    pub rewind: RewindCapability,
    pub turn_state: TurnState,
    pub turn_is_latest: bool,
    pub turn_has_target: bool,
    pub next_turn_has_target: bool,
    pub turn_in_current_session: bool,
    pub turn_has_file_changes: bool,
    pub turn_has_command_changes: bool,
    pub turns_removed: usize,
    pub session_is_hot: bool,
    pub session_can_resume: bool,
    pub harness_available: bool,
    pub parent_chat_exists: bool,
    pub in_flight: bool,
    pub read_only: bool,
    pub chat_running: bool,
}

/// Observable per-turn message actions admitted by the session's `RewindCapability`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TurnMessageActions {
    pub can_fork: bool,
    pub fork_disabled_reason: Option<&'static str>,
    pub can_rewind_conversation: bool,
    pub rewind_disabled_reason: Option<&'static str>,
    pub can_rewind_files: bool,
    pub files_stay_changed: bool,
    pub retry_uses_rewind: bool,
    pub turns_removed: usize,
    pub in_flight: bool,
}

/// Computes which Fork / Rewind / Retry-in-place controls are valid for a turn strictly from
/// its session's declared `RewindCapability` and residency (never by harness name).
pub fn resolve_turn_message_actions(input: TurnActionInput) -> TurnMessageActions {
    if input.read_only || input.chat_running || !input.turn_state.is_terminal() {
        return TurnMessageActions::default();
    }
    let rewind = input.rewind;
    let fork_latest_only = rewind.fork_latest || rewind.targets == RewindTargets::LatestTurn;
    let fork_target_ok = if fork_latest_only {
        input.turn_is_latest
    } else {
        // P3-16: mid-history fork requires BOTH the next turn boundary (Claude) and this turn's
        // own native target (Codex inclusive lastTurnId) so offered Fork buttons never fail.
        input.turn_is_latest || (input.next_turn_has_target && input.turn_has_target)
    };
    // P2-3 / S-034: offer Fork when it can succeed; otherwise disabled with a plain-English reason
    // strictly from declared `RewindCapability` (never by harness name).
    let (can_fork, fork_disabled_reason) = if !rewind.fork_at {
        (
            false,
            Some("This agent does not support forking conversations."),
        )
    } else if !fork_target_ok {
        (false, None)
    } else if input.turn_state != TurnState::Completed {
        (
            false,
            Some("This answer was cut off before it finished, so it cannot be forked."),
        )
    } else if !input.harness_available {
        (
            false,
            Some("Install or enable this harness in Settings, Harnesses to fork."),
        )
    } else if !input.session_is_hot && !input.session_can_resume {
        (false, Some("This session cannot be resumed right now."))
    } else if !input.turn_in_current_session && !input.parent_chat_exists {
        (
            false,
            Some("The parent chat was deleted, so this inherited turn cannot be forked."),
        )
    } else if !input.turn_in_current_session && fork_latest_only {
        (
            false,
            Some("Forking inherited history is only available from the parent chat's latest turn."),
        )
    } else {
        (true, None)
    };
    let rewind_target_ok = if rewind.targets == RewindTargets::LatestTurn {
        input.turn_is_latest
    } else {
        input.turn_has_target
    };
    let (can_rewind_conversation, rewind_disabled_reason) =
        if !rewind.effects.conversation || !rewind_target_ok {
            (false, None)
        } else if !input.turn_in_current_session {
            (
                false,
                Some("Rewind is only available for messages in the agent's current session."),
            )
        } else if input.session_is_hot
            || (rewind.on_resume && rewind.targets != RewindTargets::LatestTurn)
        {
            (true, None)
        } else {
            (false, None)
        };
    // CC6 + P3-1: offer Restore files ONLY when the harness supports file_preview AND
    // the cut range actually changed at least one file.
    let can_rewind_files = can_rewind_conversation
        && (input.session_is_hot || input.session_can_resume)
        && rewind.effects.files
        && rewind.effects.file_preview
        && input.turn_has_file_changes;
    // P1-2: Retry-in-place rewinds ONLY on the latest turn so older turns never delete later turns.
    let retry_uses_rewind = can_rewind_conversation && input.turn_is_latest;
    TurnMessageActions {
        can_fork,
        fork_disabled_reason,
        can_rewind_conversation,
        rewind_disabled_reason,
        can_rewind_files,
        files_stay_changed: can_rewind_conversation
            && (input.turn_has_command_changes
                || (input.turn_has_file_changes && !can_rewind_files)),
        retry_uses_rewind,
        turns_removed: if can_rewind_conversation {
            input.turns_removed.max(1)
        } else {
            0
        },
        in_flight: input.in_flight,
    }
}

impl ChatPane {
    pub(super) fn dismiss_rewind_menu_overlay(&mut self, cx: &mut gpui::Context<Self>) {
        if self.rewind_menu_turn_id.take().is_some() {
            cx.notify();
        } else {
            cx.propagate();
        }
    }
}

fn action_icon_btn(id: String, icon: impl Into<gpui_component::Icon>, tip: &'static str) -> Button {
    ghost_icon_button(SharedString::from(id), icon, tip).tooltip_placement(Placement::Bottom)
}

/// Shared Retry button (`O4`, `P1-2`): rewinds in place on the latest turn only, otherwise resends.
pub(super) fn retry_turn_button(
    id: String,
    prompt: SentPrompt,
    chat_id: String,
    session_id: String,
    turn_id: String,
    use_rewind: bool,
    st: Entity<WorkbenchState>,
) -> Button {
    let tip = if use_rewind {
        "Retry from here (rewinds latest turn)"
    } else {
        "Retry prompt"
    };
    action_icon_btn(id, AssetIcon::RefreshCw, tip).on_click(move |_, _, cx| {
        let (prompt, cid, sid, tid) = (
            prompt.clone(),
            chat_id.clone(),
            session_id.clone(),
            turn_id.clone(),
        );
        st.update(cx, |s, cx| {
            if use_rewind {
                s.rewind_chat_to_turn(cid, sid, tid, false, Some(prompt), cx);
            } else {
                s.retry_turn(cid, sid, tid, prompt, cx);
            }
        });
    })
}

impl TurnMessageActions {
    /// Shared `"Fork from here"` ghost icon button shown on user and assistant messages when admitted.
    pub(super) fn fork_button(
        &self,
        id: String,
        chat_id: Option<&str>,
        turn_id: &str,
        st: &Entity<WorkbenchState>,
    ) -> Option<Button> {
        let (chat_id, turn_id, st) = (chat_id?.to_owned(), turn_id.to_owned(), st.clone());
        let tip = match self.fork_disabled_reason {
            None if !self.can_fork => return None,
            _ if self.in_flight => "Waking session…",
            reason => reason.unwrap_or("Fork from here"),
        };
        let selector = id.clone();
        let button =
            action_icon_btn(id, AssetIcon::GitBranch, tip).debug_selector(move || selector.clone());
        Some(if self.in_flight {
            button.loading(true).disabled(true)
        } else if self.fork_disabled_reason.is_some() {
            button.disabled(true)
        } else {
            button.on_click(move |_, _, cx| {
                let (chat_id, turn_id) = (chat_id.clone(), turn_id.clone());
                st.update(cx, |s, cx| s.fork_chat_from_turn(chat_id, turn_id, cx));
            })
        })
    }
}

pub(super) struct RewindControlProps<'a> {
    pub id: String,
    pub slot_tag: &'a str,
    pub chat_id: String,
    pub session_id: String,
    pub turn_id: String,
    pub can_rewind_files: bool,
    pub files_stay_changed: bool,
    pub turns_removed: usize,
    pub has_unloaded_newer: bool,
    pub menu_open: bool,
    pub disabled_reason: Option<&'static str>,
    pub in_flight: bool,
}

/// Shared `"Rewind to before this message"` button on user messages (`P1-2`, `P2-3`, `P2-6`, `P3-2`, `CC6`):
/// asks confirmation whenever multiple turns would be removed or `"Restore files"` is available,
/// shows a disabled button with explanation tooltip on inherited turns, and closes on outside click or Escape.
pub(super) fn rewind_turn_control(
    props: RewindControlProps<'_>,
    pane: &Entity<ChatPane>,
    st: Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let RewindControlProps {
        id,
        slot_tag,
        chat_id,
        session_id,
        turn_id,
        can_rewind_files,
        files_stay_changed,
        turns_removed,
        has_unloaded_newer,
        menu_open,
        disabled_reason,
        in_flight,
    } = props;
    let dbg_btn = format!("rewind-u-{slot_tag}-{turn_id}");
    if in_flight || disabled_reason.is_some() {
        let tip = if in_flight {
            "Working…"
        } else {
            disabled_reason.unwrap_or("Rewind unavailable")
        };
        return action_icon_btn(id, IconName::Undo2, tip)
            .debug_selector(move || dbg_btn.clone())
            .loading(in_flight)
            .disabled(true)
            .into_any_element();
    }
    let needs_choice =
        can_rewind_files || files_stay_changed || turns_removed > 1 || has_unloaded_newer;
    if !needs_choice {
        return action_icon_btn(id, IconName::Undo2, "Rewind to before this message")
            .debug_selector(move || dbg_btn.clone())
            .on_click(move |_, _, cx| {
                let (cid, sid, tid) = (chat_id.clone(), session_id.clone(), turn_id.clone());
                st.update(cx, |s, cx| {
                    s.rewind_chat_to_turn(cid, sid, tid, false, None, cx)
                });
            })
            .into_any_element();
    }
    if !menu_open {
        let toggle_pane = pane.clone();
        let tid = turn_id.clone();
        return action_icon_btn(id, IconName::Undo2, "Rewind to before this message…")
            .debug_selector(move || dbg_btn.clone())
            .on_click(move |_, win, cx| {
                if !crate::popover::PopoverDismissRegistry::should_open_on_toggle(
                    "rewind-menu",
                    false,
                    win,
                    cx,
                ) {
                    return;
                }
                let target = tid.clone();
                let dismiss_pane = toggle_pane.clone();
                crate::popover::PopoverDismissRegistry::register(
                    "rewind-menu",
                    std::rc::Rc::new(move |cx| {
                        dismiss_pane.update(cx, |p, cx| {
                            let was_open = p.rewind_menu_turn_id.take().is_some();
                            if was_open {
                                cx.notify();
                            }
                            was_open
                        })
                    }),
                    cx,
                );
                toggle_pane.update(cx, |p, cx| {
                    p.rewind_menu_turn_id = Some(target);
                    cx.notify();
                });
            })
            .into_any_element();
    }
    let choice_pill = |suffix: &str, label: String, restore_files: bool| {
        let (cid, sid, tid) = (chat_id.clone(), session_id.clone(), turn_id.clone());
        let close_pane = pane.clone();
        let st_c = st.clone();
        let hover = palette.row_hover;
        let dbg = format!("rewind-choice-{suffix}-{slot_tag}-{turn_id}");
        div()
            .id(SharedString::from(format!("{id}-{suffix}")))
            .debug_selector(move || dbg.clone())
            .px(px(7.0))
            .py(px(2.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if restore_files {
                palette.warning
            } else {
                palette.text_primary
            })
            .hover(move |s| s.bg(hover))
            .on_click(move |_, _, cx| {
                crate::popover::PopoverDismissRegistry::unregister("rewind-menu", cx);
                close_pane.update(cx, |p, cx| {
                    p.rewind_menu_turn_id = None;
                    cx.notify();
                });
                st_c.update(cx, |s, cx| {
                    s.rewind_chat_to_turn(
                        cid.clone(),
                        sid.clone(),
                        tid.clone(),
                        restore_files,
                        None,
                        cx,
                    );
                });
            })
            .child(label)
    };
    let later_count = turns_removed.saturating_sub(1);
    let warn_label = match (later_count, has_unloaded_newer) {
        (0, false) => None,
        (0, true) => Some("Removes later turns not loaded:".to_owned()),
        (1, false) => Some("Removes 1 later turn:".to_owned()),
        (n, false) => Some(format!("Removes {n} later turns:")),
        (n, true) => Some(format!("Removes {n} and later turns not loaded:")),
    };
    let stay = if can_rewind_files {
        "Files changed by commands stay as they are"
    } else {
        "Changed files stay as they are"
    };
    let warn_label = match warn_label {
        warn if !files_stay_changed => warn,
        None => Some(format!("{stay}:")),
        Some(warn) => Some(format!("{stay}. {warn}")),
    };
    let conv_label = if can_rewind_files || files_stay_changed {
        "Conversation only".to_owned()
    } else {
        "Confirm rewind".to_owned()
    };
    let cancel_pane = pane.clone();
    let menu_dbg = format!("rewind-menu-{slot_tag}-{turn_id}");
    h_flex()
        .id(SharedString::from(format!("{id}-menu")))
        .debug_selector(move || menu_dbg.clone())
        .min_w_0()
        .max_w_full()
        .flex_wrap()
        .gap(px(4.0))
        .px(px(6.0))
        .py(px(1.5))
        .items_center()
        .rounded(px(6.0))
        .bg(palette.surface_elevated)
        .border_1()
        .border_color(palette.hairline_strong)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down_out(move |ev, _, cx| {
            crate::popover::PopoverDismissRegistry::dismiss_outside("rewind-menu", ev.position, cx);
        })
        .when_some(warn_label, |row, txt| {
            row.child(
                div()
                    .min_w_0()
                    .text_size(px(11.0))
                    .text_color(palette.text_muted)
                    .child(txt),
            )
        })
        .child(choice_pill("conv", conv_label, false))
        .when(can_rewind_files, |row| {
            row.child(choice_pill("files", "Restore files".to_owned(), true))
        })
        .child(
            ghost_icon_button(format!("{id}-cancel"), IconName::Close, "Cancel rewind").on_click(
                move |_, _, cx| {
                    cancel_pane.update(cx, |p, cx| {
                        p.rewind_menu_turn_id = None;
                        cx.notify();
                    });
                },
            ),
        )
        .into_any_element()
}
