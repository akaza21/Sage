use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

pub const MAX_PERSISTED_DOWNLOADS: usize = 100;

pub(crate) const DOWNLOADS_SCHEMA_SQL: &str = "CREATE TABLE IF NOT EXISTS browser_downloads (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    file_name TEXT NOT NULL CHECK (length(file_name) BETWEEN 1 AND 255),
    source_origin TEXT NOT NULL CHECK (length(source_origin) <= 512),
    final_path TEXT NOT NULL CHECK (length(final_path) BETWEEN 1 AND 2048),
    total_bytes INTEGER NOT NULL CHECK (total_bytes >= 0),
    dangerous INTEGER NOT NULL CHECK (dangerous IN (0, 1)),
    completed_at INTEGER NOT NULL CHECK (completed_at >= 0)
) STRICT;
CREATE INDEX IF NOT EXISTS browser_downloads_by_time ON browser_downloads(completed_at DESC, id DESC);";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedDownload {
    pub id: i64,
    pub file_name: String,
    pub source_origin: String,
    pub final_path: String,
    pub total_bytes: u64,
    pub dangerous: bool,
    pub completed_at: i64,
}

pub(crate) fn record_download(
    connection: &mut Connection,
    file_name: &str,
    source_origin: &str,
    final_path: &str,
    total_bytes: u64,
    dangerous: bool,
    completed_at: i64,
) -> rusqlite::Result<i64> {
    if file_name.is_empty()
        || file_name.len() > 255
        || source_origin.len() > 512
        || final_path.is_empty()
        || final_path.len() > 2048
        || completed_at < 0
    {
        return Err(rusqlite::Error::InvalidParameterName(
            "invalid persisted browser download row".into(),
        ));
    }
    let tx = connection.transaction()?;
    tx.execute(
        "INSERT INTO browser_downloads(file_name, source_origin, final_path, total_bytes, dangerous, completed_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            file_name,
            source_origin,
            final_path,
            i64::try_from(total_bytes).unwrap_or(i64::MAX),
            i64::from(dangerous),
            completed_at,
        ],
    )?;
    let row_id = tx.last_insert_rowid();
    tx.execute(
        "DELETE FROM browser_downloads WHERE id NOT IN (
            SELECT id FROM browser_downloads ORDER BY completed_at DESC, id DESC LIMIT ?1
         )",
        params![MAX_PERSISTED_DOWNLOADS as i64],
    )?;
    tx.commit()?;
    Ok(row_id)
}

pub(crate) fn list_downloads(connection: &Connection) -> rusqlite::Result<Vec<PersistedDownload>> {
    let mut stmt = connection.prepare_cached(
        "SELECT id, file_name, source_origin, final_path, total_bytes, dangerous, completed_at
         FROM browser_downloads
         ORDER BY completed_at DESC, id DESC
         LIMIT ?1",
    )?;
    let rows = stmt
        .query_map(params![MAX_PERSISTED_DOWNLOADS as i64], |row| {
            let bytes: i64 = row.get(4)?;
            let dangerous: i64 = row.get(5)?;
            Ok(PersistedDownload {
                id: row.get(0)?,
                file_name: row.get(1)?,
                source_origin: row.get(2)?,
                final_path: row.get(3)?,
                total_bytes: u64::try_from(bytes).unwrap_or(0),
                dangerous: dangerous != 0,
                completed_at: row.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub(crate) fn remove_download_by_id(connection: &Connection, id: i64) -> rusqlite::Result<usize> {
    connection.execute("DELETE FROM browser_downloads WHERE id = ?1", params![id])
}

pub(crate) fn clear_downloads(connection: &Connection) -> rusqlite::Result<usize> {
    connection.execute("DELETE FROM browser_downloads", [])
}
