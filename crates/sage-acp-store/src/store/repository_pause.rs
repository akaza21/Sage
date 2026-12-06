use rusqlite::OptionalExtension;

pub const TURN_BLOCKED: &str =
    "Can't start a turn while Sage is changing files in this repository.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepositoryPause {
    ChangingFiles,
    UntilRestart,
}

impl RepositoryPause {
    pub fn message(self) -> &'static str {
        match self {
            Self::ChangingFiles => TURN_BLOCKED,
            Self::UntilRestart => {
                "Can't start a turn while Sage is changing files in this repository. Agent turns in this repository stay paused until Sage restarts."
            }
        }
    }
}

impl std::fmt::Display for RepositoryPause {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.message())
    }
}

pub fn project_pause(
    connection: &rusqlite::Connection,
    project_id: &str,
) -> rusqlite::Result<Option<RepositoryPause>> {
    let table: Option<i64> = connection
        .query_row(
            "SELECT 1 FROM temp.sqlite_master
             WHERE type='table' AND name='repository_leases'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if table.is_none() {
        return Ok(None);
    }
    connection.query_row(
        "SELECT MAX(kept) FROM temp.repository_leases WHERE project_id=?1",
        [project_id],
        |row| {
            Ok(row.get::<_, Option<bool>>(0)?.map(|kept| {
                if kept {
                    RepositoryPause::UntilRestart
                } else {
                    RepositoryPause::ChangingFiles
                }
            }))
        },
    )
}
