use super::*;
use sage_db::query::Query;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection.script(
        "CREATE TABLE IF NOT EXISTS terminal_dock (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           visible INTEGER NOT NULL CHECK (visible IN (0, 1))
         ) STRICT;",
    )
}
