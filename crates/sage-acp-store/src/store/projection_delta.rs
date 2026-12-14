use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, params};
use sage_acp_protocol::contract::{
    EntityRevision, ProjectionRevision, SageAgentSessionId, SageChatId, SageItemId, SageProjectId,
    SageRootId, SageTurnId,
};
use sage_acp_protocol::lifecycle::ItemLifecycle;
use sage_core::encoded_len::encoded_len;
use serde::Serialize;

use sage_acp_core::ProjectionChangedV1;

use crate::projection::{ItemContent, ItemProjection, TextRole};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectionItemAppendV1 {
    pub item_id: SageItemId,
    pub revision: EntityRevision,
    pub field: &'static str,
    pub offset: usize,
    pub append_text: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectionDeltaV1 {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub projection_revision: ProjectionRevision,
    pub turn_id: SageTurnId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_revision: Option<EntityRevision>,
    pub items: Vec<ItemProjection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub item_appends: Vec<ProjectionItemAppendV1>,
}

use super::{
    StoreError,
    item_rows::{
        DELTA_FILE_TOOL_CONTEXT_LIMIT, TurnItemScope, load_single_item, load_turn_file_tool_context,
    },
    projection_decode::file_change_enrich::{
        enrich_file_change_presentations, is_file_tool_presentation,
    },
};

const MAX_TRACKED_STREAMS: usize = 32;
const MAX_TRACKED_STREAM_TEXTS: usize = 16;
const MAX_DELTA_ITEMS: usize = 8;
const MAX_DELTA_BYTES: usize = 256 * 1024;

struct StreamTextBaseline {
    field: &'static str,
    role: Option<TextRole>,
    text: String,
    utf16_len: usize,
}

#[derive(Default)]
struct StreamState {
    turn_id: String,
    activity_count: i64,
    item_revisions: HashMap<String, i64>,
    streaming_texts: HashMap<String, StreamTextBaseline>,
}

/// Tracks the last-emitted streaming turn item revisions per active
/// `(chat_id, session_id)` so `DesktopProjectionSink` can push incremental
/// `ProjectionDeltaV1` updates without full-page re-reads.
#[derive(Default)]
pub struct ProjectionDeltaTracker {
    streams: HashMap<(String, String), StreamState>,
}

impl ProjectionDeltaTracker {
    pub fn compute_pooled(
        &mut self,
        database: &sage_db::database::Database,
        event: &ProjectionChangedV1,
    ) -> Option<ProjectionDeltaV1> {
        let connection = database.try_pooled_read_connection()?;
        self.compute(&connection, event)
    }

    pub fn compute(
        &mut self,
        connection: &Connection,
        event: &ProjectionChangedV1,
    ) -> Option<ProjectionDeltaV1> {
        let key = (
            event.chat_id.as_str().to_owned(),
            event.session_id.as_str().to_owned(),
        );
        let active_turn: Option<(String, i64)> = connection
            .prepare_cached(
                "SELECT id, revision FROM turns
                 WHERE project_id=?1 AND chat_id=?2 AND session_id=?3
                   AND state NOT IN ('completed','interrupted','cancelled','failed','deliveryUnknown')
                 ORDER BY ordinal DESC, id DESC LIMIT 1",
            )
            .ok()?
            .query_row(
                params![
                    event.project_id.as_str(),
                    event.chat_id.as_str(),
                    event.session_id.as_str(),
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        let Some((turn_id_str, turn_rev_raw)) = active_turn else {
            self.streams.remove(&key);
            return None;
        };
        let activity_count: i64 = connection
            .prepare_cached("SELECT COUNT(*) FROM session_activities WHERE turn_id=?1")
            .ok()
            .and_then(|mut stmt| stmt.query_row([&turn_id_str], |row| row.get(0)).ok())
            .unwrap_or(0);
        let same_turn = self.streams.get(&key).is_some_and(|prev| {
            prev.turn_id == turn_id_str && prev.activity_count == activity_count
        });
        let current_items = load_item_revisions(
            connection,
            event.project_id.as_str(),
            event.chat_id.as_str(),
            event.session_id.as_str(),
            &turn_id_str,
        )
        .ok()?;

        if !same_turn {
            let mut next_revisions = HashMap::with_capacity(current_items.len());
            for (id, rev, _) in &current_items {
                next_revisions.insert(id.clone(), *rev);
            }
            if self.streams.len() >= MAX_TRACKED_STREAMS && !self.streams.contains_key(&key) {
                self.streams.clear();
            }
            self.streams.insert(
                key,
                StreamState {
                    turn_id: turn_id_str,
                    activity_count,
                    item_revisions: next_revisions,
                    streaming_texts: HashMap::new(),
                },
            );
            return None;
        }

        let state = self.streams.get_mut(&key).expect("same_turn implies Some");
        let mut changed_ids = Vec::new();
        let mut ineligible_or_overflow = false;
        for (id, rev, kind) in &current_items {
            if state.item_revisions.get(id).copied() == Some(*rev) {
                continue;
            }
            state.item_revisions.insert(id.clone(), *rev);
            if ineligible_or_overflow {
                continue;
            }
            if !is_delta_eligible_kind(kind) || changed_ids.len() >= MAX_DELTA_ITEMS {
                ineligible_or_overflow = true;
                continue;
            }
            changed_ids.push(id.clone());
        }
        if ineligible_or_overflow || changed_ids.is_empty() {
            if ineligible_or_overflow {
                state.streaming_texts.clear();
            }
            return None;
        }

        let project_roots = load_project_roots(connection, event.project_id.as_str()).ok()?;
        let mut items = Vec::with_capacity(changed_ids.len());
        let mut item_appends = Vec::new();
        for id in &changed_ids {
            let Ok(item) = load_single_item(connection, id, &project_roots) else {
                state.streaming_texts.clear();
                return None;
            };
            classify_delta_item(state, item, &mut items, &mut item_appends);
        }
        let has_file_tool = items.iter().any(|item| {
            matches!(
                &item.content,
                ItemContent::ToolCall { presentation, .. } if is_file_tool_presentation(presentation)
            )
        });
        if has_file_tool {
            let scope = TurnItemScope {
                project_id: event.project_id.as_str(),
                chat_id: event.chat_id.as_str(),
                session_id: event.session_id.as_str(),
                turn_id: &turn_id_str,
            };
            let Ok(mut context) = load_turn_file_tool_context(
                connection,
                &scope,
                None,
                DELTA_FILE_TOOL_CONTEXT_LIMIT,
                &project_roots,
            ) else {
                state.streaming_texts.clear();
                return None;
            };
            enrich_file_change_presentations(&mut context, &[]);
            for item in &mut items {
                let ItemContent::ToolCall { presentation, .. } = &mut item.content else {
                    continue;
                };
                if !is_file_tool_presentation(presentation) {
                    continue;
                }
                let Some(enriched) = context.iter().find(|c| c.id == item.id) else {
                    state.streaming_texts.clear();
                    return None;
                };
                if let ItemContent::ToolCall {
                    presentation: enriched_pres,
                    ..
                } = &enriched.content
                {
                    *presentation = enriched_pres.clone();
                }
            }
        }
        let items_bytes = encoded_len(&items).ok()?;
        let appends_bytes = encoded_len(&item_appends).ok()?;
        if items_bytes.saturating_add(appends_bytes) > MAX_DELTA_BYTES {
            state.streaming_texts.clear();
            return None;
        }
        let turn_id = SageTurnId::parse(turn_id_str).ok()?;
        let turn_revision = u64::try_from(turn_rev_raw)
            .ok()
            .and_then(|v| EntityRevision::new(v).ok());
        Some(ProjectionDeltaV1 {
            project_id: event.project_id.clone(),
            chat_id: event.chat_id.clone(),
            session_id: event.session_id.clone(),
            projection_revision: event.projection_revision,
            turn_id,
            turn_revision,
            items,
            item_appends,
        })
    }
}

fn streaming_text_parts(item: &ItemProjection) -> Option<(&'static str, Option<TextRole>, &str)> {
    if item.lifecycle != ItemLifecycle::Streaming || item.terminal_at.is_some() {
        return None;
    }
    match &item.content {
        ItemContent::Text { role, text, .. } => Some(("text", Some(*role), text.as_str())),
        ItemContent::ThoughtSummary { summary, .. } => Some(("summary", None, summary.as_str())),
        _ => None,
    }
}

fn classify_delta_item(
    state: &mut StreamState,
    item: ItemProjection,
    items: &mut Vec<ItemProjection>,
    item_appends: &mut Vec<ProjectionItemAppendV1>,
) {
    let id_key = item.id.as_str().to_owned();
    let Some((field, role, new_text)) = streaming_text_parts(&item) else {
        state.streaming_texts.remove(&id_key);
        items.push(item);
        return;
    };
    if let Some(prev) = state.streaming_texts.get_mut(&id_key)
        && prev.field == field
        && prev.role == role
        && new_text.len() > prev.text.len()
        && new_text.starts_with(&prev.text)
    {
        let append_text = new_text[prev.text.len()..].to_owned();
        let offset = prev.utf16_len;
        prev.utf16_len += append_text.encode_utf16().count();
        prev.text.push_str(&append_text);
        item_appends.push(ProjectionItemAppendV1 {
            item_id: item.id,
            revision: item.revision,
            field,
            offset,
            append_text,
            updated_at: item.updated_at,
        });
        return;
    }
    if state.streaming_texts.contains_key(&id_key)
        || state.streaming_texts.len() < MAX_TRACKED_STREAM_TEXTS
    {
        state.streaming_texts.insert(
            id_key,
            StreamTextBaseline {
                field,
                role,
                utf16_len: new_text.encode_utf16().count(),
                text: new_text.to_owned(),
            },
        );
    }
    items.push(item);
}

fn is_delta_eligible_kind(kind: &str) -> bool {
    matches!(
        kind,
        "text"
            | "userPrompt"
            | "thoughtSummary"
            | "plan"
            | "toolCall"
            | "extensionMessage"
            | "error"
            | "unsupported"
    )
}

fn load_item_revisions(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: &str,
) -> Result<Vec<(String, i64, String)>, StoreError> {
    let mut statement = connection.prepare_cached(
        "SELECT id, revision, kind FROM items
         WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND turn_id=?4 AND origin='primary'
         ORDER BY ordinal ASC, id ASC",
    )?;
    let rows = statement.query_map(params![project_id, chat_id, session_id, turn_id], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })?;
    let mut result = Vec::new();
    for row in rows {
        result.push(row?);
    }
    Ok(result)
}

fn load_project_roots(
    connection: &Connection,
    project_id: &str,
) -> Result<Vec<SageRootId>, StoreError> {
    let mut statement = connection
        .prepare_cached("SELECT id FROM project_roots WHERE project_id=?1 ORDER BY id ASC")?;
    let rows = statement.query_map([project_id], |row| row.get::<_, String>(0))?;
    let mut roots = Vec::new();
    for row in rows {
        if let Ok(root) = SageRootId::parse(row?) {
            roots.push(root);
        }
    }
    Ok(roots)
}

#[cfg(test)]
#[path = "projection_delta_tests.rs"]
mod tests;
