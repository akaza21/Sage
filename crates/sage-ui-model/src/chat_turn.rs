use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::fmt;
use std::hash::{Hash as _, Hasher as _};

use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, ProjectionRevision, SafeText, SageAgentSessionId, SageChatId,
    SageItemId, SageProjectId, SageTurnId,
};
use sage_acp_store::{AcpChatPage, ItemContent, ItemProjection, ProjectionDeltaV1};
use serde::Serialize;

use crate::chat_turn_projection::{chat_action_flags, is_editing_files, project_turn};

pub const MAX_CHAT_VIEW_TURNS: usize = 20;
pub const MAX_TOOL_ROLLUP_ITEMS: usize = 64;
const MAX_TURN_ITEMS: usize = 256;
const MAX_APPEND_TEXT_BYTES: usize = 262_144;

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
    pub tool_rollups: Vec<ToolRollupView>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeltaMismatch {
    OwnerMismatch,
    TurnNotFound,
    AppendTargetMissing,
    RevisionRegression,
    FieldMismatch,
    OffsetMismatch,
    AppendTooLarge,
    InvalidText,
    ItemLimitExceeded,
}

impl fmt::Display for DeltaMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::OwnerMismatch => "delta owner does not match chat page",
            Self::TurnNotFound => "delta turn not found in chat page",
            Self::AppendTargetMissing => "delta append target item not found",
            Self::RevisionRegression => "delta revision regressed",
            Self::FieldMismatch => "delta append field does not match item content",
            Self::OffsetMismatch => "delta append offset does not match current text",
            Self::AppendTooLarge => "delta append exceeds 256 KiB limit",
            Self::InvalidText => "delta append produced invalid text",
            Self::ItemLimitExceeded => "delta exceeds bounded turn item limit",
        })
    }
}

impl std::error::Error for DeltaMismatch {}

#[derive(Debug, Clone)]
struct CachedTurn {
    revision: EntityRevision,
    items_sig: u64,
    is_latest: bool,
    editing_files: bool,
    view: TurnViewModel,
}

fn turn_items_signature(turn: &sage_acp_store::TurnProjection) -> u64 {
    let mut h = DefaultHasher::new();
    std::mem::discriminant(&turn.state).hash(&mut h);
    turn.items.as_slice().len().hash(&mut h);
    turn.activities.as_slice().len().hash(&mut h);
    turn.session_activities.len().hash(&mut h);
    turn.browser_operations.as_slice().len().hash(&mut h);
    turn.browser_operations_collapsed.hash(&mut h);
    for item in turn.items.as_slice() {
        item.id.as_str().hash(&mut h);
        item.ordinal.hash(&mut h);
        item.revision.get().hash(&mut h);
        item.updated_at.hash(&mut h);
        std::mem::discriminant(&item.lifecycle).hash(&mut h);
        item.tool_state
            .map(|s| std::mem::discriminant(&s))
            .hash(&mut h);
        std::mem::discriminant(&item.content).hash(&mut h);
        match &item.content {
            ItemContent::Text { text, .. } | ItemContent::UserPrompt { text } => {
                text.as_str().len().hash(&mut h)
            }
            ItemContent::ThoughtSummary {
                summary,
                duration_ms,
                estimated_tokens,
            } => {
                summary.as_str().len().hash(&mut h);
                duration_ms.hash(&mut h);
                estimated_tokens.hash(&mut h);
            }
            ItemContent::Plan { entries, markdown } => {
                entries.as_slice().len().hash(&mut h);
                markdown.as_ref().map(|m| m.as_str().len()).hash(&mut h);
            }
            _ => {}
        }
    }
    h.finish()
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

    /// Applies a streaming `ProjectionDeltaV1` atomically and re-projects ONLY the mutated turn.
    pub fn apply_delta(
        &mut self,
        page: &mut AcpChatPage,
        delta: &ProjectionDeltaV1,
    ) -> Result<&ChatViewModel, DeltaMismatch> {
        if page.project_id != delta.project_id
            || page.chat_id != delta.chat_id
            || page.current_session_id.as_ref() != Some(&delta.session_id)
        {
            return Err(DeltaMismatch::OwnerMismatch);
        }
        if delta.items.iter().any(|item| {
            item.project_id != delta.project_id
                || item.chat_id != delta.chat_id
                || item.session_id != delta.session_id
                || item.turn_id != delta.turn_id
        }) {
            return Err(DeltaMismatch::OwnerMismatch);
        }
        let turn_count = page.turns.as_slice().len().min(MAX_CHAT_VIEW_TURNS);
        let Some(turn_index) = page.turns.as_slice()[..turn_count]
            .iter()
            .position(|turn| turn.id == delta.turn_id && turn.session_id == delta.session_id)
        else {
            return Err(DeltaMismatch::TurnNotFound);
        };
        let target = &page.turns.as_slice()[turn_index];
        if let Some(rev) = delta.turn_revision
            && rev < target.revision
        {
            return Err(DeltaMismatch::RevisionRegression);
        }
        let next_items = apply_delta_items(target.items.as_slice(), delta)?;
        let bounded_items =
            BoundedVec::new("items", next_items).map_err(|_| DeltaMismatch::ItemLimitExceeded)?;
        let turn_mut = &mut page.turns.as_mut_slice()[turn_index];
        turn_mut.items = bounded_items;
        if let Some(rev) = delta.turn_revision {
            turn_mut.revision = rev;
        }
        page.projection_revision = delta.projection_revision;

        let can_patch_single = self.current.as_ref().is_some_and(|cur| {
            cur.project_id == page.project_id
                && cur.chat_id == page.chat_id
                && cur.turns.len() == turn_count
                && cur
                    .turns
                    .get(turn_index)
                    .is_some_and(|t| t.id == delta.turn_id)
        });
        if !can_patch_single {
            return Ok(self.apply_page(page));
        }

        let updated_turn = &page.turns.as_slice()[turn_index];
        let is_latest = turn_index == 0;
        let editing_files = is_editing_files(page, updated_turn);
        let items_sig = turn_items_signature(updated_turn);
        let updated_view = project_turn(updated_turn, editing_files, is_latest);
        self.turn_cache.insert(
            updated_turn.id.clone(),
            CachedTurn {
                revision: updated_turn.revision,
                items_sig,
                is_latest,
                editing_files,
                view: updated_view.clone(),
            },
        );
        let (cancellable_turn_id, compact_available, review_available) = chat_action_flags(page);
        let current = self.current.as_mut().expect("checked above");
        current.projection_revision = page.projection_revision;
        current.current_session_id = page.current_session_id.clone();
        current.cancellable_turn_id = cancellable_turn_id;
        current.compact_available = compact_available;
        current.review_available = review_available;
        current.turns[turn_index] = updated_view;
        Ok(self.current.as_ref().expect("current view model present"))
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

fn apply_delta_items(
    existing_items: &[ItemProjection],
    delta: &ProjectionDeltaV1,
) -> Result<Vec<ItemProjection>, DeltaMismatch> {
    let mut next_items = existing_items.to_vec();
    let mut index_by_id: HashMap<SageItemId, usize> = next_items
        .iter()
        .enumerate()
        .map(|(idx, item)| (item.id.clone(), idx))
        .collect();
    let mut needs_sort = false;

    for incoming in &delta.items {
        if let Some(&idx) = index_by_id.get(&incoming.id) {
            let existing = &next_items[idx];
            if incoming.revision < existing.revision {
                return Err(DeltaMismatch::RevisionRegression);
            }
            if existing.ordinal != incoming.ordinal {
                needs_sort = true;
            }
            next_items[idx] = incoming.clone();
        } else {
            if next_items.len() >= MAX_TURN_ITEMS {
                return Err(DeltaMismatch::ItemLimitExceeded);
            }
            if let Some(prev) = next_items.last()
                && (prev.ordinal, prev.id.as_str()) > (incoming.ordinal, incoming.id.as_str())
            {
                needs_sort = true;
            }
            index_by_id.insert(incoming.id.clone(), next_items.len());
            next_items.push(incoming.clone());
        }
    }

    for append in &delta.item_appends {
        let Some(&idx) = index_by_id.get(&append.item_id) else {
            return Err(DeltaMismatch::AppendTargetMissing);
        };
        let existing = &mut next_items[idx];
        if append.revision < existing.revision {
            return Err(DeltaMismatch::RevisionRegression);
        }
        if append.revision == existing.revision {
            continue;
        }
        let target_text = match (append.field, &mut existing.content) {
            ("text", ItemContent::Text { text, .. }) => text,
            ("summary", ItemContent::ThoughtSummary { summary, .. }) => summary,
            _ => return Err(DeltaMismatch::FieldMismatch),
        };
        let current = target_text.as_str();
        if current.encode_utf16().count() != append.offset {
            return Err(DeltaMismatch::OffsetMismatch);
        }
        if current.len().saturating_add(append.append_text.len()) > MAX_APPEND_TEXT_BYTES {
            return Err(DeltaMismatch::AppendTooLarge);
        }
        let mut combined = String::with_capacity(current.len() + append.append_text.len());
        combined.push_str(current);
        combined.push_str(&append.append_text);
        *target_text =
            SafeText::new(append.field, combined).map_err(|_| DeltaMismatch::InvalidText)?;
        existing.revision = append.revision;
        existing.updated_at = append.updated_at;
    }

    if needs_sort {
        next_items.sort_by(|a, b| {
            a.ordinal
                .cmp(&b.ordinal)
                .then_with(|| a.id.as_str().cmp(b.id.as_str()))
        });
    }
    Ok(next_items)
}
