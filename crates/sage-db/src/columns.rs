use rusqlite::Connection;
use sage_core::error::AppResult;

use crate::error::SqliteResultExt;

pub fn has_column(connection: &Connection, table: &str, column: &str) -> AppResult<bool> {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name=?2)",
            [table, column],
            |row| row.get(0),
        )
        .db()
}
