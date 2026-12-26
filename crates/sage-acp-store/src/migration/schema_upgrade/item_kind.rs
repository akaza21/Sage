use rusqlite::{Connection, Transaction};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::invalid;

pub(super) fn add_compaction_notice(transaction: &Transaction<'_>) -> AppResult<()> {
    rebuild_items(
        transaction,
        "CREATE TABLE items (",
        "items_v17",
        "'text', 'thoughtSummary', 'plan', 'toolCall', 'toolUpdateResult',",
        "'text', 'thoughtSummary', 'plan', 'compactionNotice', 'toolCall', 'toolUpdateResult',",
    )
}

pub(super) fn add_image(transaction: &Transaction<'_>) -> AppResult<()> {
    rebuild_items(
        transaction,
        "CREATE TABLE \"items\" (",
        "items_v18",
        "'text', 'thoughtSummary', 'plan', 'compactionNotice', 'toolCall', 'toolUpdateResult',",
        "'text', 'thoughtSummary', 'plan', 'compactionNotice', 'image', 'toolCall', 'toolUpdateResult',",
    )
}

fn rebuild_items(
    connection: &Connection,
    original_prefix: &str,
    replacement_table: &str,
    old_kind: &str,
    new_kind: &str,
) -> AppResult<()> {
    let original: String = connection
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE type='table' AND name='items'",
            [],
            |row| row.get(0),
        )
        .db()?;
    if original.matches(old_kind).count() != 1 || !original.starts_with(original_prefix) {
        return invalid("item table source is not the exact admitted shape");
    }
    let replacement = original
        .replacen(
            original_prefix,
            &format!("CREATE TABLE {replacement_table} ("),
            1,
        )
        .replacen(old_kind, new_kind, 1);
    let schema_objects = connection
        .prepare("SELECT name, sql FROM sqlite_schema WHERE tbl_name='items' AND type IN ('index','trigger') AND sql IS NOT NULL ORDER BY type,name").db()?
        .query_map([], |row| <(String, String)>::try_from(row)).db()?
        .collect::<Result<Vec<_>, _>>().db()?;
    let names = schema_objects
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>();
    if names
        != [
            "idx_items_owner",
            "ux_items_external_epoch_kind",
            "deny_item_delete",
            "deny_item_invalid_transition",
            "deny_terminal_item_mutation",
            "deny_tool_invalid_transition",
            "release_deleted_item_usage",
        ]
    {
        return invalid("item indexes or triggers are incomplete");
    }
    let count: i64 = connection
        .query_row("SELECT COUNT(*) FROM items", [], |row| row.get(0))
        .db()?;
    connection.execute_batch(&replacement).db()?;
    connection.execute_batch(&format!(
        "INSERT INTO {replacement_table} SELECT * FROM items; DROP TABLE items; ALTER TABLE {replacement_table} RENAME TO items;"
    )).db()?;
    for (_, sql) in schema_objects {
        connection.execute_batch(&sql).db()?;
    }
    let copied: i64 = connection
        .query_row("SELECT COUNT(*) FROM items", [], |row| row.get(0))
        .db()?;
    if copied != count {
        return invalid("item rebuild changed its row count");
    }
    Ok(())
}
