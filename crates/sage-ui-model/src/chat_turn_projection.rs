use std::mem::discriminant;

use sage_acp_protocol::{
    contract::{SageItemId, SageTurnId},
    intent::ImageSource,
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

pub(crate) fn chat_action_flags(page: &AcpChatPage) -> (Option<SageTurnId>, bool, bool) {
    let Some(session) = page.current_session() else {
        return (None, false, false);
    };
    let Some(epoch) = session.runtime_epoch else {
        return (None, false, false);
    };
    let mut turns = page.turns.as_slice().iter().collect::<Vec<_>>();
    turns.retain(|turn| turn.session_id == session.id);
    let settled = turns.iter().all(|turn| turn.state.is_terminal());
    turns.retain(|turn| turn.runtime_epoch == epoch && is_live_turn_state(turn.state));
    let cancellable = match turns[..] {
        [turn] if session.capabilities.cancel => Some(turn.id.clone()),
        _ => None,
    };
    (
        cancellable,
        settled && session.capabilities.native_session_compact,
        settled && session.capabilities.native_review,
    )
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

fn has_plan_text(item: &ItemProjection) -> bool {
    matches!(
        &item.content,
        ItemContent::Plan { markdown: Some(plan), .. } if !plan.as_str().trim().is_empty()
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
    let is_opening_prompt = |item: &ItemProjection| {
        is_text_role(item, TextRole::User)
            || (matches!(item.content, ItemContent::UserPrompt { .. })
                && first_agent_ord.is_none_or(|ord| item.ordinal < ord))
    };
    let ids_where = |wanted: &dyn Fn(&ItemProjection) -> bool| -> Vec<SageItemId> {
        let items = primary.iter().filter(|item| wanted(item));
        items.map(|item| item.id.clone()).collect()
    };
    let prompt_item_ids = ids_where(&is_opening_prompt);
    let attachment_item_ids = ids_where(&is_user_image);

    let hide_compaction = turn
        .session_activities
        .iter()
        .any(|a| a.kind.as_str() == "compaction");
    let mut chrono: Vec<&ItemProjection> = primary
        .into_iter()
        .filter(|item| {
            !is_user_image(item)
                && !is_opening_prompt(item)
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

    let last = |wanted: &dyn Fn(&ItemProjection) -> bool| {
        let mut newest_first = chrono.iter().rev().copied();
        newest_first.find(|item| wanted(item))
    };
    let last_when_ended =
        |wanted: &dyn Fn(&ItemProjection) -> bool| terminal.then(|| last(wanted)).flatten();
    let plan_item = last_when_ended(&|item| {
        matches!(
            &item.content,
            ItemContent::Plan { entries, .. } if !entries.is_empty()
        ) || has_plan_text(item)
    });
    let tail_item = last_when_ended(&|item| {
        !matches!(
            item.content,
            ItemContent::Plan { .. }
                | ItemContent::ThoughtSummary { .. }
                | ItemContent::Error { .. }
                | ItemContent::UserPrompt { .. }
        )
    });
    let live_thought = last(&|item| {
        matches!(item.content, ItemContent::ThoughtSummary { .. }) && !item.lifecycle.is_terminal()
    });

    let final_answer = tail_item.filter(|item| is_text_role(item, TextRole::Assistant));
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

    let plan_at = plan_item
        .filter(|item| has_plan_text(item))
        .map_or(0, |plan| {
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

fn tool_family(p: &ToolPresentation) -> ToolRollupFamily {
    use {ToolPresentation as P, ToolRollupFamily as F};
    match p {
        P::Edit { .. } | P::Create { .. } | P::Delete { .. } | P::Move { .. } => F::Edit,
        P::Read { .. } | P::List { .. } | P::Search { .. } => F::Explore,
        P::Fetch { .. } | P::WebSearch { .. } => F::WebSearch,
        P::Execute { .. } => F::Execute,
        P::Mcp { .. } => F::Mcp,
        P::Subagent { .. } => F::Subagent,
        P::ImageView { .. } | P::Think { .. } | P::SwitchMode { .. } | P::Other { .. } => F::Other,
    }
}

fn same_group(first: &ToolPresentation, next: &ToolPresentation) -> bool {
    use ToolPresentation::{Execute, Subagent};
    match (first, next) {
        (
            Subagent { task_lifecycle, .. },
            Subagent {
                task_lifecycle: next,
                ..
            },
        ) => task_lifecycle == next,
        _ if !joinable(first) || !joinable(next) => false,
        (Execute { activity, .. }, Execute { activity: next, .. }) => activity == next,
        _ => match tool_family(first) {
            ToolRollupFamily::Other => discriminant(first) == discriminant(next),
            family => family == tool_family(next),
        },
    }
}

/// A mode change is its own row, never folded into a tool group (`H5`).
fn joinable(p: &ToolPresentation) -> bool {
    use ToolPresentation::{Subagent, SwitchMode};
    !matches!(p, Subagent { .. } | SwitchMode { .. }) && presentation_label(p) != COMPACTED_LABEL
}

fn build_tool_rollups(working_items: &[&ItemProjection], turn_ended: bool) -> Vec<ToolRollupView> {
    let mut rollups = Vec::new();
    let mut rest = working_items;
    while let Some((item, after)) = rest.split_first() {
        let Some(first) = tool_presentation(item) else {
            rest = after;
            continue;
        };
        let joined = after
            .iter()
            .take(MAX_TOOL_ROLLUP_ITEMS - 1)
            .take_while(|item| tool_presentation(item).is_some_and(|next| same_group(first, next)));
        let (group, after_group) = rest.split_at(1 + joined.count());
        rest = after_group;
        let live = !turn_ended
            && group
                .iter()
                .any(|item| item.tool_state.is_some_and(|state| !state.is_terminal()));
        let family = tool_family(first);
        rollups.push(ToolRollupView {
            family,
            label: family.rollup_label(live, group.len(), presentation_label(first)),
            live,
            item_ids: group.iter().map(|item| item.id.clone()).collect(),
        });
    }
    rollups
}
