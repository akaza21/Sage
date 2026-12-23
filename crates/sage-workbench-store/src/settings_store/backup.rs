use std::path::Path;

use rusqlite::{Connection, OptionalExtension as _};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

pub(super) fn backup_once(connection: &Connection, path: &Path, suffix: &str) -> bool {
    let Some(name) = path.file_name().filter(|_| path != Path::new(":memory:")) else {
        return true;
    };
    let sibling = |suffix: &str| {
        let mut sibling = name.to_os_string();
        sibling.push(".");
        sibling.push(suffix);
        path.with_file_name(sibling)
    };
    let backup = sibling(suffix);
    if backup.exists() {
        return true;
    }
    let partial = sibling(&format!("{suffix}.partial"));
    let Some(target) = partial.to_str() else {
        return false;
    };
    let _ = std::fs::remove_file(&partial);
    let copied = connection
        .execute("VACUUM INTO ?1", [target])
        .map_err(|error| error.to_string())
        .and_then(|_| std::fs::rename(&partial, &backup).map_err(|error| error.to_string()));
    if let Err(error) = copied {
        tracing::warn!(%error, suffix, "settings backup failed; migration skipped");
        let _ = std::fs::remove_file(&partial);
        return false;
    }
    true
}

pub(super) fn table_sql(connection: &Connection, table: &str) -> AppResult<Option<String>> {
    connection
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |row| row.get(0),
        )
        .optional()
        .db()
}
