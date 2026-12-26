use std::path::Path;
#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use sage_core::error::AppResult;
use sage_core::files::reject_path_alias;

use crate::error::SqliteResultExt;
use crate::query::Query;

/// Proves the database file at a path is still the one the migration opened
/// and anchored. The migration lives in the app, so it hands its anchor in.
pub trait PathAnchor: std::fmt::Debug + Send + Sync {
    fn verify_path(&self, path: &Path) -> AppResult<()>;
}

/// Applies the settings every Sage database is written with.
pub(crate) fn configure_writer(
    connection: &Connection,
    busy_ms: u32,
    cache_kib: u32,
) -> AppResult<()> {
    connection.script(&format!(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = {busy_ms};
         PRAGMA wal_autocheckpoint = 256;
         PRAGMA journal_size_limit = 8388608;
         PRAGMA cache_size = -{cache_kib};"
    ))
}

/// Opens a private database next to Sage's own, never through a link.
pub(crate) fn open_private(directory: &Path, name: &str) -> AppResult<Connection> {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        reject_path_alias(&directory.join(format!("{name}{suffix}")))?;
    }
    Connection::open(directory.join(name)).db()
}

pub(crate) fn open_read_only(path: &Path, anchor: &dyn PathAnchor) -> AppResult<Connection> {
    anchor.verify_path(path)?;
    let reader = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .db()?;
    anchor.verify_path(path)?;
    Ok(reader)
}

#[cfg(any(test, feature = "store-sql", feature = "test-support"))]
pub(crate) fn open_reader(
    path: &Path,
    anchor: &dyn PathAnchor,
    busy_timeout: Duration,
) -> AppResult<Connection> {
    let reader = open_read_only(path, anchor)?;
    reader.busy_timeout(busy_timeout).db()?;
    reader.pragma_update(None, "query_only", true).db()?;
    reader.pragma_update(None, "cache_size", -1024).db()?;
    anchor.verify_path(path)?;
    Ok(reader)
}
