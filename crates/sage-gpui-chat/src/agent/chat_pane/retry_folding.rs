//! The rows of a chat: one for each turn, with the failed attempts before it folded.

use std::collections::HashMap;

use gpui::{AnyElement, App, Entity, InteractiveElement, IntoElement, ParentElement, Styled, px};
use gpui_component::{h_flex, v_flex};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::lifecycle::{Residency, ToolState, TurnState, TurnTerminalReason};
use sage_acp_store::{ItemContent, TurnProjection};
use sage_core::text::counted;
use sage_domain::harness::{HarnessBrand, HarnessDefinition, HarnessInstallState};
use sage_ui_model::TurnViewModel;

use super::ChatPane;
use super::find_cache::FindMatch;
use super::folded_attempts::compute_retry_folding;
use super::folds::{flip, fold_header, folds};
use super::image_cache::TurnImages;
use super::tool_families::{ToolFamily, tool_family};
use super::turn::render_turn;
use super::turn_actions::{TurnActionInput, resolve_turn_message_actions};
use super::turn_ctx::TurnRenderCtx;
use super::turn_window::{TurnFrame, render_resting_turn};
use sage_gpui_core::state::{
    LoadedChat, WorkbenchState, is_edit_made, resolve_harness_id_for_binding,
};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{fold_icon, words};

#[derive(Default, PartialEq)]
pub(super) struct LoadedChatBodyProps {
    pub chat_id: Option<String>,
    pub harness_brand: Option<HarnessBrand>,
    pub active_pid: Option<String>,
    pub active_find: Option<FindMatch>,
    pub find_query: Option<String>,
    pub shimmer_phase: f32,
}

fn render_failed_attempts_disclosure(
    slot_tag: &str,
    turn_id: &str,
    count: usize,
    open: bool,
    attempts: Vec<AnyElement>,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> AnyElement {
    let key = format!("{slot_tag}-retries-{turn_id}");
    let label = counted(count, "failed attempt");
    let selector = format!("retry-attempts-{turn_id}");
    let header = fold_header(&key)
        .debug_selector(|| selector)
        .h(px(24.0))
        .gap(px(6.0))
        .child(fold_icon(open).size(px(11.0)).text_color(palette.text_dim))
        .child(words(12.0, palette.text_muted, label));
    let header = folds(header, key, pane, palette, |pane, key| {
        flip(&mut pane.expanded_turns, key);
    });
    let mut col = v_flex().w_full().min_w_0().gap(px(4.0)).child(header);
    if open && !attempts.is_empty() {
        let inner = v_flex()
            .flex_1()
            .min_w_0()
            .pl(px(12.0))
            .border_l_1()
            .border_color(palette.hairline)
            .gap(px(8.0))
            .children(attempts);
        col = col.child(h_flex().w_full().min_w_0().pl(px(10.0)).child(inner));
    }
    col.into_any_element()
}

pub(super) struct ChronologicalTurnsRenderArgs<'a> {
    pub chat: &'a LoadedChat,
    pub chat_key: &'a str,
    pub state_snap: &'a WorkbenchState,
    pub images: &'a [TurnImages],
    pub props: &'a LoadedChatBodyProps,
    pub chat_running: bool,
    pub has_pending_send: bool,
    pub cx: &'a App,
}

/// What goes away when a chat is rewound to before a turn.
#[derive(Clone, Copy, Default)]
struct Removed {
    turns: usize,
    has_file_changes: bool,
    has_command_changes: bool,
    next_turn_has_target: bool,
}

fn removed_by_rewind(turns: &[(&TurnViewModel, &TurnProjection, bool)]) -> Vec<Removed> {
    let mut sessions = HashMap::<&str, (Removed, bool)>::new();
    let removed = turns.iter().rev().map(|(_, turn, _)| {
        let session = turn.session_id.as_str();
        let (removed, next_has_target) = sessions.entry(session).or_default();
        let items = turn.items.as_slice();
        let changes = items.iter().filter(|item| is_edit_made(item));
        let changes = changes.filter_map(|item| match &item.content {
            ItemContent::FileChangeDiff { changes, .. } => Some(changes.as_slice()),
            _ => None,
        });
        for change in changes.flatten() {
            removed.has_command_changes |= change.by_command;
            removed.has_file_changes |= !change.by_command;
        }
        removed.has_file_changes |= items.iter().any(|item| {
            let ItemContent::ToolCall { presentation, .. } = &item.content else {
                return false;
            };
            item.tool_state == Some(ToolState::Completed)
                && tool_family(presentation) == ToolFamily::Edited
        });
        removed.turns += 1;
        removed.next_turn_has_target = std::mem::replace(next_has_target, turn.conversation_target);
        *removed
    });
    let mut removed: Vec<_> = removed.collect();
    removed.reverse();
    removed
}

pub(super) fn render_chronological_turn_rows(
    pane_ref: &ChatPane,
    args: &ChronologicalTurnsRenderArgs<'_>,
    turn_frame: &mut TurnFrame,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
) -> Vec<(String, AnyElement)> {
    let slot_tag = pane_ref.slot.tag();
    let narrow_pane = pane_ref
        .resize_anchor
        .measured_width()
        .is_some_and(|width| width < px(360.0));
    let chrono_turns = pane_ref.earlier_turns.chronological_turns(args.chat);
    let total_turns = chrono_turns.len();
    let chat_id = args.props.chat_id.as_deref();
    let retry_folding = compute_retry_folding(&chrono_turns, args.state_snap.transcript_display);
    let harnesses = &args.state_snap.harnesses;
    let earlier = pane_ref.earlier_turns.pages.iter().map(|entry| &entry.page);
    let pages = std::iter::once(args.chat.page.as_ref()).chain(earlier);
    let author_of = |turn: &TurnProjection| -> Option<&HarnessDefinition> {
        let mut sessions = pages.clone().flat_map(|page| page.sessions.as_slice());
        let session = sessions.find(|session| session.id == turn.session_id)?;
        let id = resolve_harness_id_for_binding(harnesses, session.binding_id.as_str())?;
        harnesses.iter().find(|harness| harness.id == id)
    };
    let authors: Vec<_> = (chrono_turns.iter())
        .map(|(_, turn, _)| author_of(turn))
        .collect();
    let chosen_harness = args.state_snap.harness_for_chat(args.chat_key);
    let harness_of = |idx: usize| authors[idx].or(chosen_harness);
    let mut offset = 0;
    let base_offsets: Vec<_> = (chrono_turns.iter())
        .map(|(_, turn, _)| {
            let before = offset;
            offset += turn.items.as_slice().len();
            before
        })
        .collect();
    let removed = removed_by_rewind(&chrono_turns);
    let is_auth_recovered = |idx: usize| {
        let turn = chrono_turns[idx].1;
        let reason = turn.terminal_reason.as_ref();
        if reason.is_none_or(|reason| reason.kind != TurnTerminalReason::AuthRequired) {
            return false;
        }
        let harness = harness_of(idx).map(|harness| harness.id.as_str());
        let failed_at = turn.terminal_at.unwrap_or(turn.updated_at);
        let mut later = idx + 1..total_turns;
        later.any(|at| {
            let same = harness_of(at).map(|harness| harness.id.as_str()) == harness;
            chrono_turns[at].1.state == TurnState::Completed && (harness.is_none() || same)
        }) || (args.state_snap).harness_auth_recovered_after(harness, failed_at)
    };
    let citation_marks = super::selection_overlay::transcript_citation_marks(
        args.state_snap,
        args.chat_key,
        pane_ref.selection.pending.as_ref(),
        pane,
    );
    let access_is_read_only = chat_id.is_some_and(|id| {
        args.state_snap.effective_access_mode_for(id, false) == SessionAccessMode::ReadOnly
    });
    let in_flight = chat_id.is_some_and(|id| args.state_snap.fork_rewind_in_flight.contains(id));
    let parent_chat_exists = args.chat.page.forked_from.as_ref().is_none_or(|parent| {
        let projects = args.state_snap.projects.iter();
        let projects = projects.chain(&args.state_snap.unscoped_chats);
        let mut chats = projects.flat_map(|project| {
            let open = project.rail_chats.iter().map(|chat| &chat.id);
            open.chain(project.rail_archived.iter().map(|chat| &chat.id))
        });
        let in_listed = args
            .state_snap
            .thread_list()
            .rows()
            .iter()
            .any(|row| row.chat_ids.iter().any(|id| id == parent.as_str()));
        let in_local_db = args.state_snap.active_host_id().is_local()
            && sage_acp_store::chat_exists(
                args.state_snap.runtime.engine().database(),
                parent.as_str(),
            )
            .unwrap_or(false);
        chats.any(|id| id == parent.as_str()) || in_listed || in_local_db
    });
    let actions_of = |idx: usize, is_latest: bool| {
        let (turn, removed) = (chrono_turns[idx].1, removed[idx]);
        let page = &args.chat.page;
        let mut sessions = page.sessions.as_slice().iter();
        let session = sessions.find(|session| session.id == turn.session_id)?;
        let in_current_session = page.current_session_id.as_ref() == Some(&turn.session_id);
        let turn_is_latest = if in_current_session {
            is_latest && !pane_ref.earlier_turns.has_newer_unloaded()
        } else {
            !removed.next_turn_has_target && removed.turns == 1
        };
        Some(resolve_turn_message_actions(TurnActionInput {
            rewind: session.capabilities.rewind,
            turn_state: turn.state,
            turn_is_latest,
            turn_has_target: turn.conversation_target,
            next_turn_has_target: removed.next_turn_has_target,
            turn_in_current_session: in_current_session,
            turn_has_file_changes: removed.has_file_changes,
            turn_has_command_changes: removed.has_command_changes,
            turns_removed: removed.turns,
            session_is_hot: session.residency == Residency::Hot,
            session_can_resume: session.next_runtime_epoch.is_some()
                || session.runtime_epoch.is_some(),
            harness_available: harness_of(idx).is_some_and(|harness| {
                harness.install_state == HarnessInstallState::Available.as_str()
            }),
            parent_chat_exists,
            in_flight,
            read_only: false,
            chat_running: args.chat_running,
        }))
    };
    let make_ctx = |idx: usize, is_latest: bool, hide_user_bubble: bool| {
        let harness = harness_of(idx);
        let turn_actions = (!hide_user_bubble).then(|| actions_of(idx, is_latest));
        TurnRenderCtx {
            pane_ref,
            pane,
            palette,
            chat_id,
            harness_id: harness.map(|harness| harness.id.as_str()),
            harness_brand: harness
                .and_then(|harness| harness.brand)
                .or(args.props.harness_brand),
            harness_display_name: harness.map(|harness| harness.name.as_str()),
            author: authors[idx],
            chat_running: args.chat_running,
            is_latest_turn: is_latest,
            read_only: false,
            access_is_read_only,
            auth_recovered: is_auth_recovered(idx),
            hide_user_bubble,
            base_item_idx: base_offsets[idx],
            active_find: args.props.active_find,
            find_query: args.props.find_query.as_deref(),
            shimmer_phase: args.props.shimmer_phase,
            transcript_display: args.state_snap.transcript_display,
            turn_actions: turn_actions.flatten().unwrap_or_default(),
            images: &args.images[idx],
            turn: chrono_turns[idx].1,
            html_thumbs: Some(&args.state_snap.html_thumb_cache),
            narrow_pane,
            annotation_marks: citation_marks.as_ref(),
        }
    };

    let mut rows = Vec::with_capacity(total_turns);
    for (display_idx, (vm, proj, from_newest_page)) in chrono_turns.iter().enumerate() {
        if retry_folding.without_row[display_idx] {
            continue;
        }
        let prior = &retry_folding.prior_attempts[display_idx];
        let turn_id = proj.id.as_str().to_owned();
        let always_drawn = display_idx + 1 == total_turns
            || pane_ref.turn_window.touched.contains(&turn_id)
            || args.props.active_find.is_some_and(|found| {
                found.turn_idx == display_idx || prior.contains(&found.turn_idx)
            });
        if let Some(height) = turn_frame.resting_height(proj, always_drawn, args.cx) {
            rows.push((turn_id, render_resting_turn(height)));
            continue;
        }
        let failed_attempts_el = (!prior.is_empty()).then(|| {
            let open = (pane_ref.expanded_turns).contains(&format!("{slot_tag}-retries-{turn_id}"));
            let shown = prior.iter().filter(|_| open).map(|&at| {
                let ctx = make_ctx(at, false, true);
                render_turn(chrono_turns[at].0, &ctx, None).into_any_element()
            });
            let rendered = shown.collect();
            render_failed_attempts_disclosure(
                slot_tag,
                &turn_id,
                prior.len(),
                open,
                rendered,
                pane,
                palette,
            )
        });
        let is_latest =
            *from_newest_page && display_idx + 1 == total_turns && !args.has_pending_send;
        let ctx = make_ctx(display_idx, is_latest, false);
        let shown = render_turn(vm, &ctx, failed_attempts_el);
        rows.push((turn_id, shown.into_any_element()));
    }
    rows
}
