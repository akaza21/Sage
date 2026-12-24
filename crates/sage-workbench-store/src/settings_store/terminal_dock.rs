use super::*;
use sage_db::error::SqliteResultExt;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS terminal_dock (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           visible INTEGER NOT NULL CHECK (visible IN (0, 1))
         ) STRICT;",
        )
        .db()?;
    Ok(())
}
