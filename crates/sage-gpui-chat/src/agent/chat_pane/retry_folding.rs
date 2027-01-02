//! The rows of a chat: one for each turn, with the failed attempts before it folded.

use std::collections::HashMap;

use gpui::{AnyElement, App, Entity, InteractiveElement, IntoElement, ParentElement, Styled, px};
use gpui_component::{h_flex, v_flex};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::lifecycle::{Residency, TurnState, TurnTerminalReason};
use sage_acp_store::{SessionProjection, TurnProjection};
use sage_core::text::counted;
use sage_domain::harness::{HarnessBrand, HarnessDefinition, HarnessInstallState};
use sage_ui_model::TurnViewModel;

use super::ChatPane;
use super::find_cache::FindMatch;
use super::folds::{flip, fold_header, folds};
use super::image_cache::TurnImages;
use super::prep_cache::{PreparedTranscript, head_continuation_chain};
use super::shimmer::ShimmerClock;
use super::turn::render_turn;
use super::turn_actions::{TurnActionInput, resolve_turn_message_actions};
use super::turn_ctx::TurnRenderCtx;
use super::turn_window::{TurnFrame, render_resting_turn};
use sage_gpui_core::state::{LoadedChat, WorkbenchState};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{fold_icon, words};

#[derive(Default, PartialEq)]
pub(super) struct LoadedChatBodyProps {
    pub chat_id: Option<String>,
    pub harness_brand: Option<HarnessBrand>,
    pub active_pid: Option<String>,
    pub active_find: Option<FindMatch>,
    pub find_query: Option<String>,
    pub shimmer_clock: Option<Entity<ShimmerClock>>,
    pub transcript_sig: u64,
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
    pub chrono_turns: &'a [(&'a TurnViewModel, &'a TurnProjection, bool)],
    pub prepared: &'a PreparedTranscript,
    pub images: &'a [TurnImages],
    pub props: &'a LoadedChatBodyProps,
    pub chat_running: bool,
    pub has_pending_send: bool,
    pub cx: &'a App,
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
    let chrono_turns = args.chrono_turns;
    let total_turns = chrono_turns.len();
    let chat_id = args.props.chat_id.as_deref();
    let retry_folding = &args.prepared.retry_folding;
    let harnesses = &args.state_snap.harnesses;
    let author_at = |idx: usize| -> Option<&HarnessDefinition> {
        let hid = args.prepared.author_harness_ids.get(idx)?.as_deref()?;
        harnesses.iter().find(|harness| harness.id == hid)
    };
    let chosen_harness = args.state_snap.harness_for_chat(args.chat_key);
    let harness_of = |idx: usize| author_at(idx).or(chosen_harness);
    let base_offsets = &args.prepared.base_offsets;
    let removed = &args.prepared.removed;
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
    let parent_chat_exists = args.prepared.parent_chat_exists;
    let page = &args.chat.page;
    let mut session_by_id: HashMap<&str, &SessionProjection> = HashMap::new();
    for session in std::iter::once(page.as_ref())
        .chain(pane_ref.earlier_turns.pages.iter().map(|entry| &entry.page))
        .flat_map(|p| p.sessions.as_slice())
    {
        session_by_id.entry(session.id.as_str()).or_insert(session);
    }
    let head_chain = head_continuation_chain(
        page.current_session_id.as_ref().map(|id| id.as_str()),
        session_by_id.values().copied(),
    );
    let head_session = page.current_session();
    let actions_of = |idx: usize, is_latest: bool| {
        let (turn, removed) = (chrono_turns[idx].1, removed[idx]);
        let in_current_session = head_chain.contains(turn.session_id.as_str());
        let session = if in_current_session {
            head_session.or_else(|| session_by_id.get(turn.session_id.as_str()).copied())
        } else {
            session_by_id.get(turn.session_id.as_str()).copied()
        }?;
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
            turn_has_file_checkpoint: turn.has_file_checkpoint,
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
            author: author_at(idx),
            chat_running: args.chat_running,
            is_latest_turn: is_latest,
            read_only: false,
            access_is_read_only,
            auth_recovered: is_auth_recovered(idx),
            hide_user_bubble,
            base_item_idx: base_offsets[idx],
            active_find: args.props.active_find,
            find_query: args.props.find_query.as_deref(),
            shimmer_clock: args.props.shimmer_clock.as_ref(),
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
