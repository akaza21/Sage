use rusqlite::{Connection, params};
use sage_acp_protocol::contract::SageRootId;

use crate::StoreError;
use crate::projection::ItemProjection;

use super::{
    projection_decode::{ItemRow, decode_item},
    rows::FromRow,
};

pub(super) const CROSS_PAGE_DIFF_LOOKAHEAD: i64 = 64;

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
