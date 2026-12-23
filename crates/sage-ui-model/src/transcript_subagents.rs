use std::collections::HashSet;

use sage_acp_protocol::contract::SageActivityId;
use sage_acp_store::{ItemContent, ItemProjection, SubagentPresentationOrigin, ToolPresentation};

use crate::{SubagentOrigin, SubagentUiState};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptSubagent {
    pub item_id: String,
    pub child_thread_id: Option<String>,
    pub label: String,
    pub state: SubagentUiState,
    pub origin: SubagentOrigin,
    pub session_id: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub terminal_at: Option<i64>,
}

impl TranscriptSubagent {
    fn from_item(item: &ItemProjection, label: &str) -> Self {
        Self {
            item_id: item.id.as_str().to_owned(),
            child_thread_id: None,
            label: label.to_owned(),
            state: SubagentUiState::from_native(None, item.tool_state, Some(item.lifecycle)),
            origin: SubagentOrigin::Native,
            session_id: item.session_id.as_str().to_owned(),
            model: None,
            effort: None,
            created_at: item.created_at,
            updated_at: item.updated_at,
            terminal_at: item.terminal_at,
        }
    }
}

pub fn transcript_subagents<'a>(
    turns: impl IntoIterator<Item = &'a [ItemProjection]>,
    mut seen: HashSet<String>,
) -> Vec<TranscriptSubagent> {
    let mut subagents = Vec::new();
    for turn_items in turns {
        for item in turn_items {
            let subagent = match &item.content {
                ItemContent::Collaboration { .. } => collaboration_subagent(item, &mut seen),
                ItemContent::ToolCall {
                    presentation:
                        ToolPresentation::Subagent {
                            label,
                            activity_id,
                            origin,
                            ..
                        },
                    ..
                } => match origin {
                    SubagentPresentationOrigin::SageRun => {
                        let state = SubagentUiState::from_spawn_call(item.tool_state);
                        if state == SubagentUiState::NotStarted {
                            continue;
                        }
                        let child = activity_id.as_ref().map(|id| id.as_str().to_owned());
                        child
                            .as_ref()
                            .is_none_or(|id| seen.insert(id.clone()))
                            .then(|| TranscriptSubagent {
                                child_thread_id: child,
                                state,
                                origin: SubagentOrigin::SageRun,
                                ..TranscriptSubagent::from_item(item, label.as_str())
                            })
                    }
                    SubagentPresentationOrigin::Native => tool_subagent(
                        turn_items,
                        item,
                        activity_id.as_ref(),
                        label.as_str(),
                        &mut seen,
                    ),
                },
                _ => None,
            };
            subagents.extend(subagent);
        }
    }
    subagents
}

fn collaboration_subagent(
    item: &ItemProjection,
    seen: &mut HashSet<String>,
) -> Option<TranscriptSubagent> {
    let ItemContent::Collaboration {
        label,
        receiver_labels,
        agent_key,
        agent_keys,
        agent_states,
        model,
        reasoning_effort,
        ..
    } = &item.content
    else {
        return None;
    };
    let child = agent_key
        .as_ref()
        .or_else(|| agent_keys.as_slice().first())
        .map(|key| key.as_str());
    if child.is_some_and(|id| !seen.insert(id.to_owned())) {
        return None;
    }
    seen.insert(item.id.as_str().to_owned());
    let states = agent_states.as_slice();
    let reported = states
        .iter()
        .find(|(key, _)| Some(key.as_str()) == child)
        .or_else(|| states.first())
        .map(|(_, state)| state.as_str());
    let label = receiver_labels
        .as_slice()
        .first()
        .map_or(label.as_str(), |receiver| receiver.as_str());
    Some(TranscriptSubagent {
        child_thread_id: child.map(str::to_owned),
        state: SubagentUiState::from_native(reported, item.tool_state, Some(item.lifecycle)),
        model: model.as_ref().map(|model| model.as_str().to_owned()),
        effort: reasoning_effort
            .as_ref()
            .map(|effort| effort.as_str().to_owned()),
        ..TranscriptSubagent::from_item(item, label)
    })
}

fn tool_subagent(
    turn_items: &[ItemProjection],
    item: &ItemProjection,
    activity_id: Option<&SageActivityId>,
    label: &str,
    seen: &mut HashSet<String>,
) -> Option<TranscriptSubagent> {
    let subagent = TranscriptSubagent::from_item(item, label);
    let Some((collaboration, child)) =
        resolve_subagent_child_binding(turn_items, item, activity_id, label)
    else {
        return Some(subagent);
    };
    if seen.contains(child) || seen.contains(collaboration) {
        return None;
    }
    seen.extend([child.to_owned(), collaboration.to_owned()]);
    Some(TranscriptSubagent {
        item_id: collaboration.to_owned(),
        child_thread_id: Some(child.to_owned()),
        ..subagent
    })
}

/// Correlates a `ToolPresentation::Subagent` item with a sibling `ItemContent::Collaboration`
/// in the same turn so clicking the row opens its real persisted child transcript.
/// Returns `(collaboration_item_id, child_thread_id)`.
pub fn resolve_subagent_child_binding<'a>(
    turn_items: &'a [ItemProjection],
    sub_item: &'a ItemProjection,
    activity_id: Option<&SageActivityId>,
    label: &str,
) -> Option<(&'a str, &'a str)> {
    let target_act = activity_id.or(sub_item.activity_id.as_ref());
    if let Some(target) = target_act {
        for item in turn_items {
            if let ItemContent::Collaboration {
                activity_id: col_act,
                agent_key,
                agent_keys,
                ..
            } = &item.content
                && col_act.as_ref().or(item.activity_id.as_ref()) == Some(target)
                && let Some(child) = agent_key
                    .as_ref()
                    .map(|k| k.as_str())
                    .or_else(|| agent_keys.as_slice().first().map(|k| k.as_str()))
            {
                return Some((item.id.as_str(), child));
            }
        }
    }
    let needle = label.trim();
    if !needle.is_empty() {
        for item in turn_items {
            if let ItemContent::Collaboration {
                label: col_label,
                receiver_labels,
                agent_key,
                agent_keys,
                ..
            } = &item.content
            {
                let role = receiver_labels
                    .as_slice()
                    .first()
                    .map(|r| r.as_str())
                    .unwrap_or_else(|| col_label.as_str())
                    .trim();
                if role.eq_ignore_ascii_case(needle)
                    && let Some(child) = agent_key
                        .as_ref()
                        .map(|k| k.as_str())
                        .or_else(|| agent_keys.as_slice().first().map(|k| k.as_str()))
                {
                    return Some((item.id.as_str(), child));
                }
            }
        }
    }
    None
}
