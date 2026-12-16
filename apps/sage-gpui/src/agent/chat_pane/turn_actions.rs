//! Capability-driven per-message Fork / Rewind / Retry actions (`H1`, `O4`).
//!
//! Driven exclusively by `RewindCapability` from `SessionProjection::capabilities.rewind`
//! (zero harness-name branching). Unsupported actions are hidden completely.

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{IconName, Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::intent::{RewindCapability, RewindTargets};

use super::ChatPane;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

/// Observable per-turn message actions admitted by the session's `RewindCapability`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TurnMessageActions {
    pub can_fork: bool,
    pub can_rewind_conversation: bool,
    pub can_rewind_files: bool,
    pub retry_uses_rewind: bool,
}

/// Computes which Fork / Rewind / Retry-in-place controls are valid for a turn strictly from
/// its session's declared `RewindCapability` and residency (never by harness name).
pub fn resolve_turn_message_actions(
    rewind: RewindCapability,
    turn_is_terminal: bool,
    turn_is_latest: bool,
    turn_has_target: bool,
    session_is_hot: bool,
    read_only: bool,
    chat_running: bool,
) -> TurnMessageActions {
    if read_only || chat_running || !turn_is_terminal {
        return TurnMessageActions::default();
    }
    let fork_target_ok = if rewind.fork_latest || rewind.targets == RewindTargets::LatestTurn {
        turn_is_latest
    } else {
        turn_has_target
    };
    let can_fork = rewind.fork_at && session_is_hot && fork_target_ok;
    let rewind_target_ok = if rewind.targets == RewindTargets::LatestTurn {
        turn_is_latest
    } else {
        turn_has_target
    };
    let can_rewind_conversation = rewind.effects.conversation
        && rewind_target_ok
        && (session_is_hot || (rewind.on_resume && rewind.targets != RewindTargets::LatestTurn));
    let can_rewind_files = can_rewind_conversation
        && session_is_hot
        && rewind.effects.files
        && (rewind.effects.file_preview || turn_is_latest);
    TurnMessageActions {
        can_fork,
        can_rewind_conversation,
        can_rewind_files,
        retry_uses_rewind: can_rewind_conversation,
    }
}

/// Shared Retry button (`O4`): rewinds in place when supported, otherwise resends the prompt.
pub(super) fn retry_turn_button(
    id: String,
    prompt_text: String,
    chat_id: String,
    session_id: String,
    turn_id: String,
    use_rewind: bool,
    st: Entity<WorkbenchState>,
) -> Button {
    let tip = if use_rewind {
        "Retry from here (rewinds turn)"
    } else {
        "Retry prompt"
    };
    Button::new(SharedString::from(id))
        .icon(AssetIcon::RefreshCw)
        .ghost()
        .xsmall()
        .compact()
        .tooltip(tip)
        .on_click(move |_, _, cx| {
            let text = prompt_text.clone();
            let cid = chat_id.clone();
            let sid = session_id.clone();
            let tid = turn_id.clone();
            st.update(cx, |s, cx| {
                if use_rewind {
                    s.rewind_chat_to_turn(cid, sid, tid, false, Some(text), cx);
                } else {
                    let _ = s.dispatch_prompt_to_chat(Some(cid), text, false, cx);
                }
            });
        })
}

/// Shared `"Fork from here"` ghost icon button shown on user and assistant messages when admitted.
pub(super) fn fork_turn_button(
    id: String,
    dbg_selector: String,
    chat_id: String,
    turn_id: String,
    st: Entity<WorkbenchState>,
) -> Button {
    Button::new(SharedString::from(id))
        .debug_selector(move || dbg_selector.clone())
        .icon(AssetIcon::GitBranch)
        .ghost()
        .xsmall()
        .compact()
        .tooltip("Fork from here")
        .on_click(move |_, _, cx| {
            let cid = chat_id.clone();
            let tid = turn_id.clone();
            st.update(cx, |s, cx| s.fork_chat_from_turn(cid, tid, cx));
        })
}

pub(super) struct RewindControlProps<'a> {
    pub id: String,
    pub slot_tag: &'a str,
    pub chat_id: String,
    pub session_id: String,
    pub turn_id: String,
    pub can_rewind_files: bool,
    pub menu_open: bool,
}

/// Shared `"Rewind to here"` button on user messages; offers inline `"Conversation only"` vs
/// `"Restore files"` choice when the harness admits file restoration.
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
        menu_open,
    } = props;
    let dbg_btn = format!("rewind-u-{slot_tag}-{turn_id}");
    if !can_rewind_files {
        return Button::new(SharedString::from(id))
            .debug_selector(move || dbg_btn.clone())
            .icon(IconName::Undo2)
            .ghost()
            .xsmall()
            .compact()
            .tooltip("Rewind to here")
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
        return Button::new(SharedString::from(id))
            .debug_selector(move || dbg_btn.clone())
            .icon(IconName::Undo2)
            .ghost()
            .xsmall()
            .compact()
            .tooltip("Rewind to here…")
            .on_click(move |_, _, cx| {
                let target = tid.clone();
                toggle_pane.update(cx, |p, cx| {
                    p.rewind_menu_turn_id = Some(target);
                    cx.notify();
                });
            })
            .into_any_element();
    }
    let choice_pill = |suffix: &str, label: &'static str, restore_files: bool| {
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
    let cancel_pane = pane.clone();
    h_flex()
        .gap(px(4.0))
        .px(px(6.0))
        .py(px(1.5))
        .items_center()
        .rounded(px(6.0))
        .bg(palette.surface_elevated)
        .border_1()
        .border_color(palette.hairline_strong)
        .child(choice_pill("conv", "Conversation only", false))
        .child(choice_pill("files", "Restore files", true))
        .child(
            Button::new(SharedString::from(format!("{id}-cancel")))
                .icon(IconName::Close)
                .ghost()
                .xsmall()
                .compact()
                .tooltip("Cancel rewind")
                .on_click(move |_, _, cx| {
                    cancel_pane.update(cx, |p, cx| {
                        p.rewind_menu_turn_id = None;
                        cx.notify();
                    });
                }),
        )
        .into_any_element()
}
