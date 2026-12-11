use sage_domain::chat::{
    AgentChatSplit, DEFAULT_SPLIT_PERCENT, MAX_SPLIT_PERCENT, MIN_SPLIT_PERCENT,
};
use serde::{Deserialize, Serialize};

const MAX_ID_BYTES: usize = 512;

/// User intent against the bounded max-2 persistent chat split in Agent mode.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AgentChatSplitIntent {
    OpenToSide {
        focused_chat_id: String,
        target_chat_id: String,
    },
    ReplaceFocused {
        focused_chat_id: Option<String>,
        next_chat_id: String,
    },
    SwapPanes,
    SetPercent {
        split_percent: u8,
    },
    CloseSlot {
        closing_chat_id: String,
    },
    Clear,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentChatSplitTransition {
    pub pair: Option<AgentChatSplit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub survivor: Option<String>,
    pub changed: bool,
}

fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_ID_BYTES && !value.chars().any(char::is_control)
}

/// Ephemeral (`side-*`) and delegated (`sub-*`) chats cannot enter a persistent split pair.
fn is_persistent_chat_id(chat_id: &str) -> bool {
    valid_id(chat_id) && !chat_id.starts_with("side-") && !chat_id.starts_with("sub-")
}

fn clamp_split_percent(value: u8) -> u8 {
    value.clamp(MIN_SPLIT_PERCENT, MAX_SPLIT_PERCENT)
}

pub fn normalize_agent_chat_split(mut record: AgentChatSplit) -> Option<AgentChatSplit> {
    if !valid_id(&record.project_id)
        || !is_persistent_chat_id(&record.primary_chat_id)
        || !is_persistent_chat_id(&record.secondary_chat_id)
        || record.primary_chat_id == record.secondary_chat_id
    {
        return None;
    }
    record.split_percent = clamp_split_percent(record.split_percent);
    Some(record)
}

/// Pure, deterministic reducer for Agent mode's bounded max-2 visible chat split.
pub fn reduce_agent_chat_split(
    project_id: &str,
    current: Option<&AgentChatSplit>,
    intent: AgentChatSplitIntent,
) -> AgentChatSplitTransition {
    let cur = current
        .filter(|pair| pair.project_id == project_id)
        .cloned()
        .and_then(normalize_agent_chat_split);
    if !valid_id(project_id) {
        return AgentChatSplitTransition {
            pair: None,
            survivor: None,
            changed: false,
        };
    }

    match intent {
        AgentChatSplitIntent::OpenToSide {
            focused_chat_id,
            target_chat_id,
        } => {
            if !is_persistent_chat_id(&focused_chat_id)
                || !is_persistent_chat_id(&target_chat_id)
                || focused_chat_id == target_chat_id
            {
                return unchanged(cur);
            }
            if let Some(ref pair) = cur
                && (pair.primary_chat_id == target_chat_id
                    || pair.secondary_chat_id == target_chat_id)
            {
                return unchanged(cur);
            }
            let next = match cur {
                Some(mut pair) => {
                    if focused_chat_id == pair.secondary_chat_id {
                        pair.primary_chat_id = target_chat_id;
                    } else {
                        pair.secondary_chat_id = target_chat_id;
                    }
                    pair
                }
                None => AgentChatSplit {
                    project_id: project_id.to_owned(),
                    primary_chat_id: focused_chat_id,
                    secondary_chat_id: target_chat_id,
                    split_percent: DEFAULT_SPLIT_PERCENT,
                },
            };
            AgentChatSplitTransition {
                pair: Some(next),
                survivor: None,
                changed: true,
            }
        }
        AgentChatSplitIntent::ReplaceFocused {
            focused_chat_id,
            next_chat_id,
        } => {
            let Some(mut pair) = cur else {
                return unchanged(None);
            };
            if !is_persistent_chat_id(&next_chat_id)
                || pair.primary_chat_id == next_chat_id
                || pair.secondary_chat_id == next_chat_id
            {
                return unchanged(Some(pair));
            }
            if focused_chat_id.as_deref() == Some(pair.secondary_chat_id.as_str()) {
                pair.secondary_chat_id = next_chat_id;
            } else {
                pair.primary_chat_id = next_chat_id;
            }
            AgentChatSplitTransition {
                pair: Some(pair),
                survivor: None,
                changed: true,
            }
        }
        AgentChatSplitIntent::SwapPanes => {
            let Some(pair) = cur else {
                return unchanged(None);
            };
            let next = AgentChatSplit {
                project_id: pair.project_id,
                primary_chat_id: pair.secondary_chat_id,
                secondary_chat_id: pair.primary_chat_id,
                split_percent: clamp_split_percent(100u8.saturating_sub(pair.split_percent)),
            };
            AgentChatSplitTransition {
                pair: Some(next),
                survivor: None,
                changed: true,
            }
        }
        AgentChatSplitIntent::SetPercent { split_percent } => {
            let Some(mut pair) = cur else {
                return unchanged(None);
            };
            let clamped = clamp_split_percent(split_percent);
            if clamped == pair.split_percent {
                return unchanged(Some(pair));
            }
            pair.split_percent = clamped;
            AgentChatSplitTransition {
                pair: Some(pair),
                survivor: None,
                changed: true,
            }
        }
        AgentChatSplitIntent::CloseSlot { closing_chat_id } => {
            let Some(pair) = cur else {
                return unchanged(None);
            };
            let survivor = if closing_chat_id == pair.primary_chat_id {
                pair.secondary_chat_id
            } else if closing_chat_id == pair.secondary_chat_id {
                pair.primary_chat_id
            } else {
                return unchanged(Some(pair));
            };
            AgentChatSplitTransition {
                pair: None,
                survivor: Some(survivor),
                changed: true,
            }
        }
        AgentChatSplitIntent::Clear => AgentChatSplitTransition {
            pair: None,
            survivor: None,
            changed: cur.is_some(),
        },
    }
}

fn unchanged(pair: Option<AgentChatSplit>) -> AgentChatSplitTransition {
    AgentChatSplitTransition {
        pair,
        survivor: None,
        changed: false,
    }
}
