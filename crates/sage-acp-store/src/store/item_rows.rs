use rusqlite::{Connection, Row, params};
use sage_acp_protocol::contract::SageRootId;

use crate::StoreError;
use crate::projection::ItemProjection;

use super::projection_decode::{ItemRow, decode_item};

pub(super) const CROSS_PAGE_DIFF_LOOKAHEAD: i64 = 64;
pub(super) const DELTA_FILE_TOOL_CONTEXT_LIMIT: i64 = 256;

const ITEM_COLUMN_NAMES: [&str; 20] = [
    "id",
    "project_id",
    "chat_id",
    "session_id",
    "turn_id",
    "runtime_epoch",
    "ordinal",
    "origin",
    "activity_id",
    "kind",
    "lifecycle",
    "tool_state",
    "external_item_id",
    "payload_json",
    "payload_bytes",
    "payload_digest",
    "revision",
    "created_at",
    "updated_at",
    "terminal_at",
];

/// Returns the canonical 20-column `items` SELECT list, optionally prefixed with a table alias.
pub(super) fn item_columns_sql(alias: Option<&str>) -> String {
    match alias {
        Some(prefix) => ITEM_COLUMN_NAMES
            .iter()
            .map(|col| format!("{prefix}.{col}"))
            .collect::<Vec<_>>()
            .join(","),
        None => ITEM_COLUMN_NAMES.join(","),
    }
}

/// Maps the canonical 20-column `items` projection row starting at column 0.
pub(super) fn item_row_from_sql(row: &Row<'_>) -> rusqlite::Result<ItemRow> {
    Ok(ItemRow {
        id: row.get(0)?,
        project_id: row.get(1)?,
        chat_id: row.get(2)?,
        session_id: row.get(3)?,
        turn_id: row.get(4)?,
        runtime_epoch: row.get(5)?,
        ordinal: row.get(6)?,
        origin: row.get(7)?,
        activity_id: row.get(8)?,
        kind: row.get(9)?,
        lifecycle: row.get(10)?,
        tool_state: row.get(11)?,
        external_item_id: row.get(12)?,
        payload_json: row.get(13)?,
        payload_bytes: row.get(14)?,
        payload_digest: row.get(15)?,
        revision: row.get(16)?,
        created_at: row.get(17)?,
        updated_at: row.get(18)?,
        terminal_at: row.get(19)?,
    })
}

pub(super) fn load_single_item(
    connection: &Connection,
    item_id: &str,
    project_roots: &[SageRootId],
) -> Result<ItemProjection, StoreError> {
    let sql = format!("SELECT {} FROM items WHERE id=?1", item_columns_sql(None));
    let mut statement = connection.prepare_cached(&sql)?;
    let row = statement.query_row([item_id], item_row_from_sql)?;
    decode_item(row, None, project_roots)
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
        item_columns_sql(None)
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
        items.push(decode_item(item_row_from_sql(row)?, None, project_roots)?);
    }
    Ok(items)
}
