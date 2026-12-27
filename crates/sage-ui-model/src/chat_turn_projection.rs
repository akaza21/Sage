use std::collections::HashSet;

use sage_acp_protocol::{
    contract::SageItemId,
    declared_test::CommandActivity,
    intent::{ImageSource, TextPhase},
    lifecycle::TurnState,
};
use sage_acp_store::{
    AcpChatPage, ItemContent, ItemOrigin, ItemProjection, TextRole, ToolPresentation,
    TurnProjection,
};

use crate::chat_turn::{
    MAX_TOOL_ROLLUP_ITEMS, ToolRollupFamily, ToolRollupView, TurnViewModel,
    mid_turn_messages_and_answers,
};

const COMPACTED_LABEL: &str = "Context automatically compacted";

fn is_live_turn_state(state: TurnState) -> bool {
    matches!(
        state,
        TurnState::Sending
            | TurnState::Running
            | TurnState::WaitingModel
            | TurnState::WaitingTool
            | TurnState::WaitingApproval
            | TurnState::WaitingUser
    )
}

pub(crate) fn chat_action_flags(
    page: &AcpChatPage,
) -> (Option<sage_acp_protocol::contract::SageTurnId>, bool, bool) {
    let Some(session) = page.current_session() else {
        return (None, false, false);
    };
    let Some(epoch) = session.runtime_epoch else {
        return (None, false, false);
    };
    let mut cancellable = None;
    let mut active_live_count = 0usize;
    let mut has_nonterminal = false;
    for turn in page.turns.as_slice() {
        if turn.session_id != session.id {
            continue;
        }
        if !turn.state.is_terminal() {
            has_nonterminal = true;
        }
        if turn.runtime_epoch == epoch && is_live_turn_state(turn.state) {
            active_live_count += 1;
            cancellable = Some(&turn.id);
        }
    }
    let cancellable_turn_id = if session.capabilities.cancel && active_live_count == 1 {
        cancellable.cloned()
    } else {
        None
    };
    let compact_available = !has_nonterminal && session.capabilities.native_session_compact;
    let review_available = !has_nonterminal && session.capabilities.native_review;
    (cancellable_turn_id, compact_available, review_available)
}

fn item_ownership_matches(
    page: &AcpChatPage,
    turn: &TurnProjection,
    item: &ItemProjection,
) -> bool {
    let origin_matches = match item.origin {
        ItemOrigin::Primary => item.activity_id.is_none(),
        ItemOrigin::HarnessActivity => item.activity_id.as_ref().is_some_and(|aid| {
            turn.activities
                .as_slice()
                .iter()
                .any(|a| &a.id == aid && a.turn_id == turn.id)
        }),
    };
    page.sessions
        .as_slice()
        .iter()
        .any(|s| s.id == turn.session_id)
        && item.project_id == page.project_id
        && item.chat_id == page.chat_id
        && item.session_id == turn.session_id
        && item.turn_id == turn.id
        && item.runtime_epoch == turn.runtime_epoch
        && origin_matches
}

pub(crate) fn is_editing_files(page: &AcpChatPage, turn: &TurnProjection) -> bool {
    page.current_session_id.as_ref() == Some(&turn.session_id)
        && page.current_session().and_then(|s| s.runtime_epoch) == Some(turn.runtime_epoch)
        && !turn.state.is_terminal()
        && turn.items.as_slice().iter().any(|item| {
            matches!(item.content, ItemContent::FileChangeDiff { .. })
                && !item.lifecycle.is_terminal()
                && item_ownership_matches(page, turn, item)
        })
}

fn is_text_role(item: &ItemProjection, expected: TextRole) -> bool {
    matches!(item.content, ItemContent::Text { role, .. } if role == expected)
}

fn is_commentary(item: &ItemProjection) -> bool {
    matches!(
        item.content,
        ItemContent::Text {
            phase: Some(TextPhase::Commentary),
            ..
        }
    )
}

pub fn is_user_prompt(item: &ItemProjection) -> bool {
    is_text_role(item, TextRole::User) || matches!(item.content, ItemContent::UserPrompt { .. })
}

fn is_user_image(item: &ItemProjection) -> bool {
    matches!(
        item.content,
        ItemContent::Image {
            source: ImageSource::User,
            ..
        }
    )
}

pub(crate) fn project_turn(
    turn: &TurnProjection,
    editing_files: bool,
    is_latest: bool,
) -> TurnViewModel {
    let items = turn.items.as_slice();
    let primary: Vec<&ItemProjection> = items
        .iter()
        .filter(|i| {
            i.origin == ItemOrigin::Primary
                && !matches!(i.content, ItemContent::FileChangeDiff { .. })
        })
        .collect();
    let terminal = turn.state.is_terminal();
    let stopped = matches!(turn.state, TurnState::Cancelled | TurnState::Interrupted);
    let running = matches!(
        turn.state,
        TurnState::Sending | TurnState::Running | TurnState::WaitingModel | TurnState::WaitingTool
    );
    let failed = turn.state == TurnState::Failed;

    let first_agent_ord = primary
        .iter()
        .filter(|i| !is_user_prompt(i) && !is_user_image(i))
        .map(|i| i.ordinal)
        .min();
    let prompt_item_ids: Vec<SageItemId> = primary
        .iter()
        .filter(|i| {
            is_text_role(i, TextRole::User)
                || (matches!(i.content, ItemContent::UserPrompt { .. })
                    && first_agent_ord.is_none_or(|ord| i.ordinal < ord))
        })
        .map(|i| i.id.clone())
        .collect();
    let prompt_set: HashSet<&SageItemId> = prompt_item_ids.iter().collect();
    let attachment_item_ids: Vec<SageItemId> = primary
        .iter()
        .filter(|i| is_user_image(i))
        .map(|i| i.id.clone())
        .collect();
    let attachment_set: HashSet<&SageItemId> = attachment_item_ids.iter().collect();

    let hide_compaction = turn
        .session_activities
        .iter()
        .any(|a| a.kind.as_str() == "compaction");
    let mut chrono: Vec<&ItemProjection> = primary
        .into_iter()
        .filter(|item| {
            !attachment_set.contains(&item.id)
                && !prompt_set.contains(&item.id)
                && !(hide_compaction && matches!(item.content, ItemContent::CompactionNotice {}))
                && !matches!(
                    &item.content,
                    ItemContent::ThoughtSummary {
                        summary,
                        duration_ms: None,
                        estimated_tokens: None,
                    } if item.lifecycle.is_terminal() && summary.as_str().trim().is_empty()
                )
                && !(terminal
                    && matches!(
                        &item.content,
                        ItemContent::Text { text, .. } | ItemContent::UserPrompt { text }
                            if text.as_str().trim().is_empty()
                    ))
        })
        .collect();
    chrono.sort_by_key(|item| item.ordinal);

    let (mut tail_item, mut plan_item, mut live_thought) = (None, None, None);
    for &item in chrono.iter().rev() {
        if terminal
            && plan_item.is_none()
            && matches!(
                &item.content,
                ItemContent::Plan { entries, markdown }
                    if !entries.is_empty() || markdown.as_ref().is_some_and(|m| !m.as_str().trim().is_empty())
            )
        {
            plan_item = Some(item);
        }
        if terminal
            && tail_item.is_none()
            && !matches!(
                item.content,
                ItemContent::Plan { .. }
                    | ItemContent::ThoughtSummary { .. }
                    | ItemContent::Error { .. }
                    | ItemContent::UserPrompt { .. }
            )
        {
            tail_item = Some(item);
        }
        if live_thought.is_none()
            && matches!(item.content, ItemContent::ThoughtSummary { .. })
            && !item.lifecycle.is_terminal()
        {
            live_thought = Some(item);
        }
        if (!terminal || (tail_item.is_some() && plan_item.is_some())) && live_thought.is_some() {
            break;
        }
    }

    let answer_in_progress = chrono
        .last()
        .copied()
        .filter(|item| !terminal && !is_commentary(item));
    let final_answer = tail_item
        .or(answer_in_progress)
        .filter(|item| is_text_role(item, TextRole::Assistant));
    let failure_item = items
        .iter()
        .rfind(|i| failed && matches!(i.content, ItemContent::Error { kind: None, .. }));
    let always_visible_item_ids = mid_turn_messages_and_answers(&chrono);

    let working_items: Vec<&ItemProjection> = chrono
        .into_iter()
        .filter(|item| {
            failure_item.is_none_or(|f| f.id != item.id)
                && final_answer.is_none_or(|a| a.id != item.id)
                && !(terminal && matches!(item.content, ItemContent::Plan { .. }))
                && (!matches!(item.content, ItemContent::ThoughtSummary { .. })
                    || item.lifecycle.is_terminal()
                    || (!terminal && live_thought.is_some_and(|lt| lt.id == item.id)))
        })
        .collect();

    let editing_fallback = editing_files
        && !items.iter().any(|item| {
            matches!(
                item.content,
                ItemContent::ToolCall {
                    presentation: ToolPresentation::Edit { .. } | ToolPresentation::Create { .. },
                    ..
                }
            ) && item.tool_state.is_some_and(|s| !s.is_terminal())
        });

    let working_count = working_items.len() + usize::from(plan_item.is_some());
    let has_activities = working_count > 0
        || turn
            .session_activities
            .iter()
            .any(|a| !matches!(a.kind.as_str(), "backgroundTask" | "subagent"))
        || !turn.browser_operations.is_empty()
        || turn.browser_operations_collapsed > 0;

    let final_answer_has_text = final_answer.is_some_and(
        |item| matches!(&item.content, ItemContent::Text { text, .. } if !text.as_str().is_empty()),
    );
    let has_footer = terminal
        || final_answer_has_text
        || editing_fallback
        || is_latest
        || items
            .iter()
            .any(|i| i.origin == ItemOrigin::HarnessActivity && i.activity_id.is_none());

    let shown_plan = plan_item.filter(|item| {
        matches!(&item.content, ItemContent::Plan { markdown: Some(plan), .. } if !plan.as_str().trim().is_empty())
    });
    let plan_at = shown_plan.map_or(0, |plan| {
        working_items.partition_point(|item| item.ordinal < plan.ordinal)
    });
    let (before_plan, after_plan) = working_items.split_at(plan_at);
    let mut tool_rollups = build_tool_rollups(before_plan, terminal);
    tool_rollups.extend(build_tool_rollups(after_plan, terminal));
    let working_item_ids = working_items.into_iter().map(|i| i.id.clone()).collect();

    TurnViewModel {
        id: turn.id.clone(),
        revision: turn.revision,
        item_count: items.len() as u32,
        first_item_ordinal: items.first().map(|i| i.ordinal),
        terminal,
        stopped,
        running,
        failed,
        editing_fallback,
        has_activities,
        has_footer,
        prompt_item_ids,
        attachment_item_ids,
        plan_item_id: plan_item.map(|i| i.id.clone()),
        final_answer_id: final_answer.map(|i| i.id.clone()),
        failure_item_id: failure_item.map(|i| i.id.clone()),
        live_thought_id: live_thought.map(|i| i.id.clone()),
        working_item_ids,
        always_visible_item_ids,
        tool_rollups,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowGroupKey {
    Edit,
    Explore,
    WebSearch,
    Execute,
    ImageView,
    Think,
    SwitchMode,
    Mcp,
    Subagent(Option<bool>),
    Other,
}

fn tool_presentation(item: &ItemProjection) -> Option<&ToolPresentation> {
    match &item.content {
        ItemContent::ToolCall { presentation, .. } => Some(presentation),
        _ => None,
    }
}

fn presentation_label(p: &ToolPresentation) -> &str {
    match p {
        ToolPresentation::Read { label, .. }
        | ToolPresentation::Edit { label, .. }
        | ToolPresentation::Create { label, .. }
        | ToolPresentation::Delete { label, .. }
        | ToolPresentation::Move { label, .. }
        | ToolPresentation::List { label, .. }
        | ToolPresentation::Search { label, .. }
        | ToolPresentation::Execute { label, .. }
        | ToolPresentation::Fetch { label, .. }
        | ToolPresentation::WebSearch { label, .. }
        | ToolPresentation::ImageView { label, .. }
        | ToolPresentation::Think { label, .. }
        | ToolPresentation::SwitchMode { label, .. }
        | ToolPresentation::Mcp { label, .. }
        | ToolPresentation::Subagent { label, .. }
        | ToolPresentation::Other { label, .. } => label.as_str(),
    }
}

fn tool_family_and_key(p: &ToolPresentation) -> (ToolRollupFamily, RowGroupKey, CommandActivity) {
    use {
        CommandActivity::Ordinary, RowGroupKey as K, ToolPresentation as P, ToolRollupFamily as F,
    };
    match p {
        P::Edit { .. } | P::Create { .. } | P::Delete { .. } | P::Move { .. } => {
            (F::Edit, K::Edit, Ordinary)
        }
        P::Read { .. } | P::List { .. } | P::Search { .. } => (F::Explore, K::Explore, Ordinary),
        P::Fetch { .. } | P::WebSearch { .. } => (F::WebSearch, K::WebSearch, Ordinary),
        P::Execute { activity, .. } => (F::Execute, K::Execute, *activity),
        P::Mcp { .. } => (F::Mcp, K::Mcp, Ordinary),
        P::Subagent { task_lifecycle, .. } => (F::Subagent, K::Subagent(*task_lifecycle), Ordinary),
        P::ImageView { .. } => (F::Other, K::ImageView, Ordinary),
        P::Think { .. } => (F::Other, K::Think, Ordinary),
        P::SwitchMode { .. } => (F::Other, K::SwitchMode, Ordinary),
        P::Other { .. } => (F::Other, K::Other, Ordinary),
    }
}

/// A mode change is its own row, never folded into a tool group (`H5`).
fn joinable(p: &ToolPresentation) -> bool {
    use ToolPresentation::{Subagent, SwitchMode};
    !matches!(p, Subagent { .. } | SwitchMode { .. }) && presentation_label(p) != COMPACTED_LABEL
}

fn build_tool_rollups(working_items: &[&ItemProjection], turn_ended: bool) -> Vec<ToolRollupView> {
    let mut rollups = Vec::new();
    let mut cursor = 0usize;
    while cursor < working_items.len() {
        let Some(first_pres) = tool_presentation(working_items[cursor]) else {
            cursor += 1;
            continue;
        };
        let (family, key, activity) = tool_family_and_key(first_pres);
        let first_joinable = joinable(first_pres);
        let start = cursor;
        cursor += 1;
        while cursor < working_items.len() && cursor - start < MAX_TOOL_ROLLUP_ITEMS {
            let Some(next_pres) = tool_presentation(working_items[cursor]) else {
                break;
            };
            let (_, next_key, next_activity) = tool_family_and_key(next_pres);
            let same_group = next_activity == activity
                && if first_joinable && joinable(next_pres) {
                    next_key == key
                } else {
                    matches!(key, RowGroupKey::Subagent(_)) && next_key == key
                };
            if !same_group {
                break;
            }
            cursor += 1;
        }
        let slice = &working_items[start..cursor];
        let live = !turn_ended
            && slice
                .iter()
                .any(|item| item.tool_state.is_some_and(|s| !s.is_terminal()));
        let label = family.rollup_label(live, slice.len(), presentation_label(first_pres));
        rollups.push(ToolRollupView {
            family,
            label,
            live,
            item_ids: slice.iter().map(|i| i.id.clone()).collect(),
        });
    }
    rollups
}
