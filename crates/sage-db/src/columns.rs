use rusqlite::Connection;
use sage_core::error::AppResult;

use crate::query::Query;

pub fn has_column(connection: &Connection, table: &str, column: &str) -> AppResult<bool> {
    connection.one(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name=?2)",
        [table, column],
        |row| row.get(0),
    )
}

pub fn add_column(
    connection: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> AppResult<()> {
    if has_column(connection, table, column)? {
        return Ok(());
    }
    connection.script(&format!(
        "ALTER TABLE {table} ADD COLUMN {column} {definition};"
    ))
}
