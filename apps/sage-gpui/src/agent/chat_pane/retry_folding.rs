//! Retry-attempt folding (`O4`) and auth-recovery derivation (`O3`) for chronological chat turns.

use gpui::{
    AnyElement, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{ItemContent, TurnProjection};
use sage_domain::harness::HarnessDefinition;
use sage_ui_model::TurnViewModel;

use super::ChatPane;
use super::artifact_card::ArtifactCardRenderCtx;
use super::header::FindMatch;
use super::image_cache::ResolvedTurnMedia;
use super::turn::render_turn;
use super::turn_items::TurnRenderCtx;
use crate::state::{LoadedChat, WorkbenchState, resolve_harness_id_for_binding};
use crate::theme::SagePalette;

pub(super) struct LoadedChatBodyProps<'a> {
    pub chat_id: Option<&'a str>,
    pub harness_brand: Option<sage_domain::harness::HarnessBrand>,
    pub active_pid: Option<&'a str>,
    pub active_find: Option<FindMatch>,
    pub find_query: Option<&'a str>,
    pub shimmer_phase: f32,
}

pub(super) struct RetryFolding {
    pub folded_into_next: Vec<bool>,
    pub prior_attempts: Vec<Vec<usize>>,
}

fn turn_first_prompt_trimmed<'a>(vm: &TurnViewModel, proj: &'a TurnProjection) -> Option<&'a str> {
    let pid = vm.prompt_item_ids.first()?;
    proj.items
        .as_slice()
        .iter()
        .find(|i| &i.id == pid)
        .and_then(|i| match &i.content {
            ItemContent::UserPrompt { text } | ItemContent::Text { text, .. } => {
                let t = text.as_str().trim();
                (!t.is_empty()).then_some(t)
            }
            _ => None,
        })
}

fn is_foldable_failed_attempt(vm: &TurnViewModel, proj: &TurnProjection) -> bool {
    let terminal_failure = vm.failed
        || vm.stopped
        || vm.failure_item_id.is_some()
        || matches!(proj.state, TurnState::Failed | TurnState::Cancelled)
        || proj.terminal_reason.is_some();
    !vm.running && terminal_failure && vm.final_answer_id.is_none()
}

/// Folds consecutive failed/stopped turns whose user prompt matches the immediately following
/// retry turn so the transcript shows ONE user bubble with an expandable `"N failed attempts"`
/// disclosure underneath it.
pub(super) fn compute_retry_folding(
    turns: &[(&TurnViewModel, &TurnProjection, bool)],
) -> RetryFolding {
    let len = turns.len();
    let mut folded_into_next = vec![false; len];
    let mut prior_attempts = vec![Vec::new(); len];
    let mut pending_chain: Vec<usize> = Vec::new();
    for i in 0..len {
        let prompt_i = turn_first_prompt_trimmed(turns[i].0, turns[i].1);
        let next_same = i + 1 < len
            && prompt_i.is_some()
            && prompt_i == turn_first_prompt_trimmed(turns[i + 1].0, turns[i + 1].1);
        if next_same && is_foldable_failed_attempt(turns[i].0, turns[i].1) {
            folded_into_next[i] = true;
            pending_chain.push(i);
        } else if !pending_chain.is_empty() {
            prior_attempts[i] = std::mem::take(&mut pending_chain);
        }
    }
    RetryFolding {
        folded_into_next,
        prior_attempts,
    }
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
    let label = if count == 1 {
        "1 failed attempt".into()
    } else {
        format!("{count} failed attempts")
    };
    let hover = palette.row_hover;
    let (toggle_pane, toggle_key) = (pane.clone(), key.clone());
    let dbg = format!("retry-attempts-{turn_id}");
    let mut col = v_flex().w_full().min_w_0().gap(px(4.0)).child(
        h_flex()
            .id(SharedString::from(key))
            .debug_selector(move || dbg.clone())
            .h(px(24.0))
            .px(px(4.0))
            .gap(px(6.0))
            .items_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click(move |_, _, cx| {
                toggle_pane.update(cx, |this, cx| {
                    if !this.expanded_turns.remove(&toggle_key) {
                        this.expanded_turns.insert(toggle_key.clone());
                    }
                    cx.notify();
                });
            })
            .child(
                Icon::new(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(px(11.0))
                .text_color(palette.text_dim),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(palette.text_muted)
                    .child(label),
            ),
    );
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
    pub media: &'a ResolvedTurnMedia,
    pub props: &'a LoadedChatBodyProps<'a>,
    pub chat_running: bool,
    pub has_pending_send: bool,
}

pub(super) fn render_chronological_turn_rows(
    pane_ref: &ChatPane,
    args: &ChronologicalTurnsRenderArgs<'_>,
    palette: &SagePalette,
    pane: &Entity<ChatPane>,
) -> Vec<(String, AnyElement)> {
    let slot_tag = pane_ref.slot.tag();
    let narrow_pane = pane_ref
        .resize_anchor
        .measured_width_px()
        .is_some_and(|w| w < 360.0);
    let chrono_turns = pane_ref.earlier_turns.chronological_turns(args.chat);
    let total_turns = chrono_turns.len();
    let retry_folding = compute_retry_folding(&chrono_turns);
    let harnesses = &args.state_snap.harnesses;
    let turn_authors: Vec<Option<&HarnessDefinition>> = chrono_turns
        .iter()
        .map(|(_, proj, _)| {
            std::iter::once(&args.chat.page)
                .chain(pane_ref.earlier_turns.pages.iter().map(|entry| &entry.page))
                .flat_map(|page| page.sessions.as_slice())
                .find(|s| s.id == proj.session_id)
                .and_then(|s| resolve_harness_id_for_binding(harnesses, s.binding_id.as_str()))
                .and_then(|hid| harnesses.iter().find(|h| h.id == hid))
        })
        .collect();
    let chosen_harness = args.state_snap.harness_for_chat(args.chat_key);
    let turn_harnesses: Vec<Option<&HarnessDefinition>> = turn_authors
        .iter()
        .map(|author| author.or(chosen_harness))
        .collect();
    let mut base_offsets = Vec::with_capacity(total_turns);
    let mut offset = 0usize;
    for (_, proj, _) in &chrono_turns {
        base_offsets.push(offset);
        offset += proj.items.as_slice().len();
    }
    // P3-21: precompute per-session suffix turn counts, file-change flags, and next-turn targets in O(n).
    let (mut turns_removed_from, mut suffix_file_changes, mut next_turn_has_target) = (
        vec![0usize; total_turns],
        vec![false; total_turns],
        vec![false; total_turns],
    );
    let mut sess_counts = std::collections::HashMap::<&str, usize>::new();
    let mut sess_files = std::collections::HashMap::<&str, bool>::new();
    let mut sess_next_target = std::collections::HashMap::<&str, bool>::new();
    for idx in (0..total_turns).rev() {
        let (_, proj, _) = &chrono_turns[idx];
        let sid = proj.session_id.as_str();
        let this_has_files = !super::format::collect_turn_file_changes(proj.items.as_slice())
            .0
            .is_empty()
            || proj.items.as_slice().iter().any(|it| {
                it.tool_state == Some(sage_acp_protocol::lifecycle::ToolState::Completed)
                    && matches!(
                        &it.content,
                        ItemContent::ToolCall {
                            presentation: sage_acp_store::ToolPresentation::Edit { .. }
                                | sage_acp_store::ToolPresentation::Create { .. }
                                | sage_acp_store::ToolPresentation::Delete { .. }
                                | sage_acp_store::ToolPresentation::Move { .. },
                            ..
                        }
                    )
            });
        let count = sess_counts.get(sid).copied().unwrap_or(0) + 1;
        let has_files = sess_files.get(sid).copied().unwrap_or(false) || this_has_files;
        let next_target = sess_next_target.get(sid).copied().unwrap_or(false);
        sess_counts.insert(sid, count);
        sess_files.insert(sid, has_files);
        sess_next_target.insert(sid, proj.conversation_target);
        turns_removed_from[idx] = count;
        suffix_file_changes[idx] = has_files;
        next_turn_has_target[idx] = next_target;
    }
    let is_auth_recovered = |idx: usize| -> bool {
        let proj = chrono_turns[idx].1;
        // P3-1: compute lazily ONLY for AuthRequired turns (O(1) fast path for all other turns).
        if !proj.terminal_reason.as_ref().is_some_and(|r| {
            r.kind == sage_acp_protocol::lifecycle::TurnTerminalReason::AuthRequired
        }) {
            return false;
        }
        let hid = turn_harnesses[idx].map(|h| h.id.as_str());
        let failed_at = proj.terminal_at.unwrap_or(proj.updated_at);
        let later_ok_here =
            chrono_turns[idx + 1..]
                .iter()
                .enumerate()
                .any(|(off, (_, later, _))| {
                    later.state == TurnState::Completed
                        && (hid.is_none()
                            || turn_harnesses[idx + 1 + off].map(|h| h.id.as_str()) == hid)
                });
        later_ok_here || args.state_snap.harness_auth_recovered_after(hid, failed_at)
    };
    let citation_marks = super::selection_overlay::transcript_citation_marks(
        args.state_snap,
        args.chat_key,
        pane_ref.selection.pending_highlight.as_ref(),
        pane,
    );
    let make_ctx = |idx: usize, is_latest: bool, hide_user_bubble: bool| -> TurnRenderCtx<'_> {
        let (_, proj, _) = chrono_turns[idx];
        let h = turn_harnesses[idx];
        let sess = args
            .chat
            .page
            .sessions
            .as_slice()
            .iter()
            .find(|s| s.id == proj.session_id);
        let in_current_session =
            args.chat.page.current_session_id.as_ref() == Some(&proj.session_id);
        let has_unloaded_newer = pane_ref.earlier_turns.has_newer_unloaded();
        let turn_actions = if hide_user_bubble {
            super::turn_actions::TurnMessageActions::default()
        } else {
            let in_flight = args
                .props
                .chat_id
                .is_some_and(|cid| args.state_snap.fork_rewind_in_flight.contains(cid));
            let parent_chat_exists = args.chat.page.forked_from.as_ref().is_none_or(|pid| {
                let in_rail = args
                    .state_snap
                    .projects
                    .iter()
                    .chain(&args.state_snap.unscoped_chats)
                    .any(|p| {
                        p.rail_chats.iter().any(|c| c.id == pid.as_str())
                            || p.rail_archived.iter().any(|c| c.id == pid.as_str())
                    });
                let database = args.state_snap.runtime.database();
                in_rail || sage_acp_store::chat_exists(database, pid.as_str()).unwrap_or(false)
            });
            let harness_available = h.is_some_and(|def| {
                def.install_state == sage_domain::harness::HarnessInstallState::Available.as_str()
            });
            // P2-3: evaluate Fork/Rewind against the turn's actual serving session and resumability.
            sess.map(|s| {
                super::turn_actions::resolve_turn_message_actions(
                    super::turn_actions::TurnActionInput {
                        rewind: s.capabilities.rewind,
                        turn_state: proj.state,
                        turn_is_latest: (is_latest && in_current_session && !has_unloaded_newer)
                            || (!in_current_session
                                && !next_turn_has_target[idx]
                                && turns_removed_from[idx] == 1),
                        turn_has_target: proj.conversation_target,
                        next_turn_has_target: next_turn_has_target[idx],
                        turn_in_current_session: in_current_session,
                        turn_has_file_changes: suffix_file_changes[idx],
                        turns_removed: turns_removed_from[idx],
                        session_is_hot: s.residency == sage_acp_protocol::lifecycle::Residency::Hot,
                        session_can_resume: s.next_runtime_epoch.is_some()
                            || s.runtime_epoch.is_some(),
                        harness_available,
                        parent_chat_exists,
                        in_flight,
                        read_only: false,
                        chat_running: args.chat_running,
                    },
                )
            })
            .unwrap_or_default()
        };
        TurnRenderCtx {
            chat_id: args.props.chat_id,
            harness_id: h.map(|x| x.id.as_str()),
            harness_brand: h.and_then(|x| x.brand).or(args.props.harness_brand),
            harness_display_name: h.map(|x| x.name.as_str()),
            author: turn_authors[idx],
            chat_running: args.chat_running,
            is_latest_turn: is_latest,
            read_only: false,
            auth_recovered: is_auth_recovered(idx),
            hide_user_bubble,
            base_item_idx: base_offsets[idx],
            active_find: args.props.active_find,
            find_query: args.props.find_query,
            shimmer_phase: args.props.shimmer_phase,
            transcript_display: args.state_snap.transcript_display,
            turn_actions,
            viewed_images: &args.media.viewed_images[idx],
            resolved_images: &args.media.resolved_images[idx],
            resolved_attachments: &args.media.attachments[idx],
            resolved_attachment_names: &args.media.attachment_names[idx],
            turn_items: proj.items.as_slice(),
            artifact_ctx: ArtifactCardRenderCtx {
                chat_id: args.props.chat_id,
                catalog: Some(pane_ref.artifact_card_cache.entries()),
                thumb_cache: Some(&args.state_snap.html_thumb_cache),
                narrow_pane,
            },
            annotation_marks: citation_marks.as_ref(),
        }
    };

    let mut rows = Vec::with_capacity(total_turns);
    for (display_idx, (vm, proj, from_newest_page)) in chrono_turns.iter().enumerate() {
        if retry_folding.folded_into_next[display_idx] {
            continue;
        }
        let prior = &retry_folding.prior_attempts[display_idx];
        let failed_attempts_el = (!prior.is_empty()).then(|| {
            let retry_key = format!("{slot_tag}-retries-{}", proj.id.as_str());
            let open = pane_ref.expanded_turns.contains(&retry_key);
            let rendered = if open {
                prior
                    .iter()
                    .map(|&pidx| {
                        let (pvm, pproj, _) = &chrono_turns[pidx];
                        render_turn(
                            pane_ref,
                            pvm,
                            pproj,
                            &make_ctx(pidx, false, true),
                            None,
                            palette,
                            pane,
                        )
                        .into_any_element()
                    })
                    .collect()
            } else {
                Vec::new()
            };
            render_failed_attempts_disclosure(
                slot_tag,
                proj.id.as_str(),
                prior.len(),
                open,
                rendered,
                pane,
                palette,
            )
        });
        let is_latest =
            *from_newest_page && display_idx + 1 == total_turns && !args.has_pending_send;
        let el = render_turn(
            pane_ref,
            vm,
            proj,
            &make_ctx(display_idx, is_latest, false),
            failed_attempts_el,
            palette,
            pane,
        )
        .into_any_element();
        rows.push((proj.id.as_str().to_owned(), el));
    }
    rows
}
