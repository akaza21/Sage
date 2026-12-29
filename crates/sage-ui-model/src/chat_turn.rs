pub(crate) mod final_answer;
mod signature;

use std::collections::HashMap;

use sage_acp_protocol::contract::{
    EntityRevision, ProjectionRevision, SageAgentSessionId, SageChatId, SageItemId, SageProjectId,
    SageTurnId,
};
use sage_acp_store::{AcpChatPage, ItemContent, ItemProjection};
use serde::Serialize;

use self::signature::turn_items_signature;
use crate::chat_turn_projection::{chat_action_flags, is_editing_files, project_turn};

pub const MAX_CHAT_VIEW_TURNS: usize = 20;
pub const MAX_TOOL_ROLLUP_ITEMS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolRollupFamily {
    Edit,
    Explore,
    WebSearch,
    Execute,
    Mcp,
    Subagent,
    Other,
}

impl ToolRollupFamily {
    pub(crate) fn rollup_label(self, live: bool, count: usize, fallback: &str) -> String {
        match self {
            Self::Edit => if live {
                "Editing files"
            } else {
                "Edited files"
            }
            .into(),
            Self::Explore => if live {
                "Exploring files"
            } else {
                "Explored files"
            }
            .into(),
            Self::WebSearch => if live {
                "Searching the web"
            } else {
                "Searched the web"
            }
            .into(),
            Self::Subagent if count > 1 => format!("Ran {count} subagents"),
            _ => fallback.to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolRollupView {
    pub family: ToolRollupFamily,
    pub label: String,
    pub live: bool,
    pub item_ids: Vec<SageItemId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnViewModel {
    pub id: SageTurnId,
    pub revision: EntityRevision,
    pub item_count: u32,
    pub first_item_ordinal: Option<u64>,
    pub terminal: bool,
    pub stopped: bool,
    pub running: bool,
    pub failed: bool,
    pub editing_fallback: bool,
    pub has_activities: bool,
    pub has_footer: bool,
    pub prompt_item_ids: Vec<SageItemId>,
    pub attachment_item_ids: Vec<SageItemId>,
    pub plan_item_id: Option<SageItemId>,
    pub final_answer_id: Option<SageItemId>,
    pub failure_item_id: Option<SageItemId>,
    pub live_thought_id: Option<SageItemId>,
    pub working_item_ids: Vec<SageItemId>,
    pub always_visible_item_ids: Vec<SageItemId>,
    pub tool_rollups: Vec<ToolRollupView>,
}

pub(crate) fn mid_turn_messages_and_answers(items: &[&ItemProjection]) -> Vec<SageItemId> {
    let (mut visible, mut answer) = (Vec::new(), None);
    for item in items {
        match &item.content {
            ItemContent::Text { text, .. } if !text.as_str().trim().is_empty() => {
                answer = Some(item.id.clone());
            }
            ItemContent::UserPrompt { text } if !text.as_str().trim().is_empty() => {
                visible.extend(answer.take());
                visible.push(item.id.clone());
            }
            _ => {}
        }
    }
    visible
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatViewModel {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub projection_revision: ProjectionRevision,
    pub current_session_id: Option<SageAgentSessionId>,
    pub cancellable_turn_id: Option<SageTurnId>,
    pub compact_available: bool,
    pub review_available: bool,
    pub turns: Vec<TurnViewModel>,
}

#[derive(Debug, Clone)]
struct CachedTurn {
    revision: EntityRevision,
    items_sig: u64,
    is_latest: bool,
    editing_files: bool,
    view: TurnViewModel,
}

/// Pure in-memory per-turn memoized view-model cache (bounded at 20 turns).
#[derive(Debug, Default)]
pub struct ChatViewModelCache {
    turn_cache: HashMap<SageTurnId, CachedTurn>,
    current: Option<ChatViewModel>,
}

impl ChatViewModelCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn current(&self) -> Option<&ChatViewModel> {
        self.current.as_ref()
    }

    /// Re-projects only turns whose `(id, revision, latest, editing_files)` changed.
    pub fn apply_page(&mut self, page: &AcpChatPage) -> &ChatViewModel {
        if self
            .current
            .as_ref()
            .is_some_and(|cur| cur.project_id != page.project_id || cur.chat_id != page.chat_id)
        {
            self.turn_cache.clear();
        }
        let slice = page.turns.as_slice();
        let count = slice.len().min(MAX_CHAT_VIEW_TURNS);
        let mut next_cache = HashMap::with_capacity(count);
        let mut turns = Vec::with_capacity(count);
        for (idx, turn) in slice.iter().take(count).enumerate() {
            let is_latest = idx == 0;
            let editing_files = is_editing_files(page, turn);
            let items_sig = turn_items_signature(turn);
            let view = match self.turn_cache.get(&turn.id) {
                Some(hit)
                    if hit.revision == turn.revision
                        && hit.items_sig == items_sig
                        && hit.is_latest == is_latest
                        && hit.editing_files == editing_files =>
                {
                    hit.view.clone()
                }
                _ => project_turn(turn, editing_files, is_latest),
            };
            next_cache.insert(
                turn.id.clone(),
                CachedTurn {
                    revision: turn.revision,
                    items_sig,
                    is_latest,
                    editing_files,
                    view: view.clone(),
                },
            );
            turns.push(view);
        }
        self.turn_cache = next_cache;
        self.current = Some(build_chat_view_model(page, turns));
        self.current.as_ref().expect("current view model was set")
    }
}

pub fn project_chat_page(page: &AcpChatPage) -> ChatViewModel {
    let slice = page.turns.as_slice();
    let count = slice.len().min(MAX_CHAT_VIEW_TURNS);
    let turns = slice
        .iter()
        .take(count)
        .enumerate()
        .map(|(idx, turn)| project_turn(turn, is_editing_files(page, turn), idx == 0))
        .collect();
    build_chat_view_model(page, turns)
}

fn build_chat_view_model(page: &AcpChatPage, turns: Vec<TurnViewModel>) -> ChatViewModel {
    let (cancellable_turn_id, compact_available, review_available) = chat_action_flags(page);
    ChatViewModel {
        project_id: page.project_id.clone(),
        chat_id: page.chat_id.clone(),
        projection_revision: page.projection_revision,
        current_session_id: page.current_session_id.clone(),
        cancellable_turn_id,
        compact_available,
        review_available,
        turns,
    }
}
