use rusqlite::{Connection, params};
use sage_acp_protocol::{
    contract::{SageRootId, SageServerRequestId},
    lifecycle::ServerRequestState,
};
use sage_core::encoded_len::encoded_len;

use crate::StoreError;
use crate::projection::{AcpChatPage, ItemContent, ItemProjection, PermissionRequestSource};

use super::{
    StoredName,
    facts::parse,
    projection_decode::{ItemRow, decode_item},
    rows::{FromRow, row},
};

const EMPTY_TURNS_JSON_BYTES: usize = "[]".len();

/// Cached JSON-encoded byte sizes for a loaded page's turns and active turn's
/// items, allowing service-layer budget checks and incremental refreshes to
/// avoid re-serializing unchanged turns.
#[derive(Debug, Clone, Default)]
pub struct PageSizeCache {
    pub turns_bytes: usize,
    pub turn_bytes: Vec<usize>,
    pub live_item_bytes: Vec<(String, usize)>,
}

/// A loaded chat page paired with its exact encoded-JSON turn byte sizes.
#[derive(Debug, Clone)]
pub struct MeasuredChatPage {
    pub page: AcpChatPage,
    pub sizes: PageSizeCache,
}

impl MeasuredChatPage {
    /// Recomputes cached turn and live-item sizes after an in-place mutation
    /// to `self.page.turns` (for example, settling lost child rows).
    pub fn remeasure_turns(&mut self) -> Result<(), StoreError> {
        let mut turn_bytes = Vec::with_capacity(self.page.turns.as_slice().len());
        let mut live_item_bytes = Vec::new();
        for turn in self.page.turns.as_slice() {
            turn_bytes.push(
                encoded_len(turn)
                    .map_err(|_| StoreError::Corrupt("turn projection serialization"))?,
            );
            if turn.terminal_at.is_none() && live_item_bytes.is_empty() {
                live_item_bytes = measure_live_items(turn.items.as_slice())?;
            }
        }
        let turns_bytes = EMPTY_TURNS_JSON_BYTES
            + turn_bytes.iter().sum::<usize>()
            + turn_bytes.len().saturating_sub(1);
        self.sizes = PageSizeCache {
            turns_bytes,
            turn_bytes,
            live_item_bytes,
        };
        Ok(())
    }
}

row! {
    pub(super) struct TurnRow {
        pub(super) id: String,
        pub(super) project_id: String,
        pub(super) chat_id: String,
        pub(super) session_id: String,
        pub(super) session_ordinal: i64,
        pub(super) runtime_epoch: i64,
        pub(super) ordinal: i64,
        pub(super) state: String,
        pub(super) revision: i64,
        pub(super) created_at: i64,
        pub(super) updated_at: i64,
        pub(super) terminal_at: Option<i64>,
        pub(super) item_before: Option<i64>,
        pub(super) is_correlated: bool,
    }
}

pub(super) struct PrevPage<'a> {
    pub(super) page: &'a AcpChatPage,
    pub(super) sizes: &'a PageSizeCache,
    pub(super) sessions_and_children_unchanged: bool,
}

pub(super) struct LoadedItems {
    pub(super) items: Vec<ItemProjection>,
    pub(super) items_bytes: usize,
    pub(super) item_sizes: Vec<(String, usize)>,
    pub(super) enriched: bool,
    pub(super) more_before: Option<i64>,
}

pub(super) fn over_page(limit: usize) -> StoreError {
    StoreError::Capacity {
        resource: "historyPage",
        limit: limit as u64,
    }
}

pub(super) fn measure_live_items(
    items: &[ItemProjection],
) -> Result<Vec<(String, usize)>, StoreError> {
    items
        .iter()
        .map(|item| {
            let bytes = encoded_len(item)
                .map_err(|_| StoreError::Corrupt("item projection serialization"))?;
            Ok((item.id.as_str().to_owned(), bytes))
        })
        .collect()
}

pub(super) const CROSS_PAGE_DIFF_LOOKAHEAD: i64 = 64;

pub(super) type PermissionLink = (
    SageServerRequestId,
    ServerRequestState,
    PermissionRequestSource,
);

const ITEM_COLUMNS: &str = "id project_id chat_id session_id turn_id runtime_epoch ordinal origin \
     activity_id kind lifecycle tool_state external_item_id payload_json payload_bytes \
     payload_digest revision created_at updated_at terminal_at";

/// The columns of `ItemRow`, read from the table or alias `items`.
pub(super) fn item_columns_sql(items: &str) -> String {
    let columns: Vec<_> = ITEM_COLUMNS
        .split(' ')
        .map(|column| format!("{items}.{column}"))
        .collect();
    columns.join(",")
}

pub(super) struct TurnItemScope<'a> {
    pub project_id: &'a str,
    pub chat_id: &'a str,
    pub session_id: &'a str,
    pub turn_id: &'a str,
}

/// Loads bounded `fileChangeDiff` and `toolCall` items for a turn (optionally starting at
/// `from_ordinal`) so both cross-page history loads and live delta updates enrich file tool
/// counts identically.
pub(super) fn load_turn_file_tool_context(
    connection: &Connection,
    scope: &TurnItemScope<'_>,
    from_ordinal: Option<i64>,
    limit: i64,
    project_roots: &[SageRootId],
) -> Result<Vec<ItemProjection>, StoreError> {
    let sql = format!(
        "SELECT {} FROM items \
         WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND turn_id=?4 \
           AND (?5 IS NULL OR ordinal>=?5) AND kind IN ('fileChangeDiff','toolCall') \
         ORDER BY ordinal ASC, id ASC LIMIT ?6",
        item_columns_sql("items")
    );
    let mut statement = connection.prepare_cached(&sql)?;
    let mut rows = statement.query(params![
        scope.project_id,
        scope.chat_id,
        scope.session_id,
        scope.turn_id,
        from_ordinal,
        limit,
    ])?;
    let mut items = Vec::new();
    while let Some(row) = rows.next()? {
        items.push(decode_item(ItemRow::from_row(row)?, None, project_roots)?);
    }
    Ok(items)
}

pub(super) fn batched_items_sql() -> String {
    format!(
        "SELECT {},r.id,r.state,r.normalized_payload_json,r.kind,
                CAST(json_extract(t.value,'$[0]') AS INTEGER) AS turn_idx
         FROM json_each(?1) t
         JOIN items i
           ON i.project_id=?2 AND i.chat_id=?3
          AND i.session_id=json_extract(t.value,'$[1]')
          AND i.turn_id=json_extract(t.value,'$[2]')
          AND (json_extract(t.value,'$[3]') IS NULL
               OR i.ordinal<CAST(json_extract(t.value,'$[3]') AS INTEGER))
         JOIN agent_sessions s ON s.id=i.session_id
         LEFT JOIN server_requests r
           ON i.kind='permissionRequest'
          AND r.kind IN ('permission','browserPermission','browserDeveloperPermission')
          AND r.project_id=i.project_id AND r.chat_id=i.chat_id
          AND r.session_id=i.session_id AND r.turn_id=i.turn_id
          AND r.runtime_epoch=i.runtime_epoch
          AND r.binding_digest=s.binding_digest
          AND r.external_request_id=i.external_item_id
         ORDER BY turn_idx ASC,i.ordinal DESC,i.id DESC LIMIT ?4",
        item_columns_sql("i")
    )
}

pub(super) fn encode_item_turn_specs(rows: &[(usize, &TurnRow)]) -> String {
    let specs: Vec<(usize, &str, &str, Option<i64>)> = rows
        .iter()
        .map(|(idx, row)| {
            (
                *idx,
                row.session_id.as_str(),
                row.id.as_str(),
                row.item_before,
            )
        })
        .collect();
    serde_json::json!(specs).to_string()
}

pub(super) fn decode_and_enrich_row(
    connection: &Connection,
    turn: &TurnRow,
    item: ItemRow,
    perm: Option<PermissionLink>,
    project_roots: &[SageRootId],
) -> Result<ItemProjection, StoreError> {
    let (kept, deny_note) = match &perm {
        Some((request, ..)) => (
            super::kept_answers::read(connection, &item.session_id, request)?,
            super::kept_answers::read_deny_note(connection, &item.session_id, request)?,
        ),
        None => (None, None),
    };
    let mut projection = decode_item(item, perm, project_roots)?;
    if let ItemContent::PermissionRequest {
        answers,
        user_deny_note,
        ..
    } = &mut projection.content
    {
        *answers = kept;
        *user_deny_note = deny_note;
    }
    if turn.terminal_at.is_some() {
        super::child_transcript::project_settled_children(connection, &mut projection)?;
    }
    Ok(projection)
}

pub(super) fn permission(
    row: &rusqlite::Row<'_>,
    item: &ItemRow,
) -> Result<Option<PermissionLink>, StoreError> {
    let request_id = row.get::<_, Option<String>>(20)?;
    let state = row.get::<_, Option<String>>(21)?;
    let normalized = row.get::<_, Option<String>>(22)?;
    let kind = row.get::<_, Option<String>>(23)?;
    match (request_id, state, normalized, kind) {
        (None, None, None, None) => Ok(None),
        (Some(id), Some(state), Some(normalized), Some(kind))
            if normalized == item.payload_json =>
        {
            Ok(Some((
                parse(id, SageServerRequestId::parse, "request id")?,
                ServerRequestState::stored(&state)?,
                match kind.as_str() {
                    "permission" => PermissionRequestSource::Harness,
                    "browserPermission" => PermissionRequestSource::Browser,
                    "browserDeveloperPermission" => PermissionRequestSource::BrowserDeveloper,
                    _ => return Err(StoreError::Corrupt("permission source")),
                },
            )))
        }
        _ => Err(StoreError::Corrupt("permission request item link")),
    }
}
