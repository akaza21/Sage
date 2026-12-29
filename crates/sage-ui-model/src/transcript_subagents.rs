use std::collections::{HashMap, HashSet};

use sage_acp_protocol::contract::SageActivityId;
use sage_acp_store::{ItemContent, ItemProjection, SubagentPresentationOrigin, ToolPresentation};

use crate::{SubagentOrigin, SubagentUiState};

const UNNAMED: &str = "Subagent";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
    let mut children = HashMap::new();
    for turn_items in turns {
        for item in turn_items {
            let subagent = match &item.content {
                ItemContent::Collaboration { .. } => {
                    collaboration_subagents(item, &mut seen, &mut children, &mut subagents);
                    None
                }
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
                        let child = activity_id.as_ref().map(|id| id.as_str().to_owned());
                        let state = SubagentUiState::of_sage_run_call(child.as_deref(), item);
                        if state == SubagentUiState::NotStarted {
                            continue;
                        }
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

/// Adds the subagents of older turns to `known`, each one once.
pub fn add_older_subagents(
    known: &mut Vec<TranscriptSubagent>,
    older: impl IntoIterator<Item = TranscriptSubagent>,
) {
    for older in older {
        let is_same = |it: &&mut TranscriptSubagent| {
            it.item_id == older.item_id
                || it.child_thread_id.is_some() && it.child_thread_id == older.child_thread_id
        };
        match known.iter_mut().find(is_same) {
            Some(known) if known.label == UNNAMED => known.label = older.label,
            Some(_) => {}
            None => known.push(older),
        }
    }
}

type ReportAge = (bool, i64, u64);

struct KnownChild {
    index: usize,
    is_bound: bool,
    reported: Option<ReportAge>,
}

fn collaboration_subagents(
    item: &ItemProjection,
    seen: &mut HashSet<String>,
    children: &mut HashMap<String, KnownChild>,
    subagents: &mut Vec<TranscriptSubagent>,
) {
    let ItemContent::Collaboration {
        label,
        receiver_labels,
        operation,
        agent_key,
        agent_keys,
        agent_states,
        current_agents,
        model,
        reasoning_effort,
        ..
    } = &item.content
    else {
        return;
    };
    let operation = operation.as_ref().map(|operation| operation.as_str());
    let keys = match agent_key {
        Some(key) => std::slice::from_ref(key),
        None => agent_keys.as_slice(),
    };
    seen.insert(item.id.as_str().to_owned());
    for (position, key) in keys.iter().enumerate() {
        let state = agent_states
            .as_slice()
            .iter()
            .find(|(child, _)| child == key)
            .map(|(_, state)| state.as_str())
            .or(match operation {
                Some("started" | "interacted") => Some("running"),
                Some("completed" | "interrupted") => operation,
                _ => None,
            });
        let state = (state.is_some() || agent_key.is_some())
            .then(|| SubagentUiState::from_native(state, item.tool_state, Some(item.lifecycle)));
        let age = (current_agents.contains(key), item.updated_at, item.ordinal);
        if !children.contains_key(key.as_str()) {
            if !seen.insert(key.as_str().to_owned()) {
                continue;
            }
            let index = subagents.len();
            subagents.push(TranscriptSubagent {
                child_thread_id: Some(key.as_str().to_owned()),
                state: SubagentUiState::Unknown,
                ..TranscriptSubagent::from_item(item, UNNAMED)
            });
            let child = KnownChild {
                index,
                is_bound: false,
                reported: None,
            };
            children.insert(key.as_str().to_owned(), child);
        }
        let Some(child) = children.get_mut(key.as_str()) else {
            continue;
        };
        let subagent = &mut subagents[child.index];
        if agent_key.is_some() && !child.is_bound {
            child.is_bound = true;
            subagent.item_id = item.id.as_str().to_owned();
        }
        let name = receiver_labels
            .as_slice()
            .get(position)
            .or(agent_key.as_ref().map(|_| label))
            .filter(|name| !name.as_str().is_empty());
        if let Some(name) = name
            && subagent.label == UNNAMED
        {
            name.as_str().clone_into(&mut subagent.label);
        }
        if let Some(state) = state
            && child.reported.is_none_or(|reported| reported < age)
        {
            child.reported = Some(age);
            subagent.state = state;
            subagent.updated_at = item.updated_at;
            subagent.terminal_at = item.terminal_at;
        }
        subagent.created_at = subagent.created_at.min(item.created_at);
        if subagent.model.is_none() {
            subagent.model = model.as_ref().map(|model| model.as_str().to_owned());
            subagent.effort = reasoning_effort
                .as_ref()
                .map(|effort| effort.as_str().to_owned());
        }
    }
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
