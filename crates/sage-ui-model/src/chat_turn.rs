mod signature;

use std::collections::HashMap;

use sage_acp_protocol::contract::{
    EntityRevision, ProjectionRevision, SageAgentSessionId, SageChatId, SageItemId, SageProjectId,
    SageTurnId,
};
use sage_acp_store::{AcpChatPage, ItemContent, ItemProjection, TurnProjection};

use self::signature::turn_items_signature;
use crate::chat_turn_projection::{chat_action_flags, is_editing_files, project_turn};

pub const MAX_CHAT_VIEW_TURNS: usize = 20;
pub const MAX_TOOL_ROLLUP_ITEMS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
            Self::Edit if live => "Editing files".into(),
            Self::Edit => "Edited files".into(),
            Self::Explore if live => "Exploring files".into(),
            Self::Explore => "Explored files".into(),
            Self::WebSearch if live => "Searching the web".into(),
            Self::WebSearch => "Searched the web".into(),
            Self::Subagent if count > 1 => format!("Ran {count} subagents"),
            _ => fallback.to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolRollupView {
    pub family: ToolRollupFamily,
    pub label: String,
    pub live: bool,
    pub item_ids: Vec<SageItemId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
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

#[derive(Debug, Clone, PartialEq, Eq)]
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

type TurnKey = (EntityRevision, u64, bool, bool);

/// Pure in-memory per-turn memoized view-model cache (bounded at 20 turns).
#[derive(Debug, Default)]
pub struct ChatViewModelCache {
    turn_cache: HashMap<SageTurnId, (TurnKey, TurnViewModel)>,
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
        let mut next_cache = HashMap::with_capacity(MAX_CHAT_VIEW_TURNS);
        let turns = shown_turns(page)
            .map(|(turn, editing_files, is_latest)| {
                let signature = turn_items_signature(turn);
                let key = (turn.revision, signature, is_latest, editing_files);
                let view = match self.turn_cache.remove(&turn.id) {
                    Some((cached, view)) if cached == key => view,
                    _ => project_turn(turn, editing_files, is_latest),
                };
                next_cache.insert(turn.id.clone(), (key, view.clone()));
                view
            })
            .collect();
        self.turn_cache = next_cache;
        self.current.insert(build_chat_view_model(page, turns))
    }
}

pub fn project_chat_page(page: &AcpChatPage) -> ChatViewModel {
    let turns = shown_turns(page)
        .map(|(turn, editing_files, is_latest)| project_turn(turn, editing_files, is_latest))
        .collect();
    build_chat_view_model(page, turns)
}

fn shown_turns(page: &AcpChatPage) -> impl Iterator<Item = (&TurnProjection, bool, bool)> {
    let turns = page.turns.as_slice().iter().take(MAX_CHAT_VIEW_TURNS);
    turns
        .enumerate()
        .map(|(index, turn)| (turn, is_editing_files(page, turn), index == 0))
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
