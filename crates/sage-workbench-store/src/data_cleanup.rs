use rusqlite::{Connection, params};
use sage_core::error::{AppError, AppResult, refuse};
use sage_db::{database::Database, query::Query};

use crate::{chat::purge::purge_chats, chat_rows::validate_chat_identifier};
use sage_acp_core::ChatRuntimeRelease;

const PAGE: i64 = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CleanupScope {
    Archived,

    Project,

    Stale(i64),
}

pub(crate) fn scope_condition(scope: CleanupScope) -> String {
    match scope {
        CleanupScope::Archived => ARCHIVED.into(),
        CleanupScope::Project => "1".into(),
        CleanupScope::Stale(cutoff) => format!(
            "c.updated_at<{cutoff}
             AND NOT EXISTS(SELECT 1 FROM turns u
             WHERE u.project_id=c.project_id AND u.chat_id=c.id AND u.terminal_at IS NULL)
             AND NOT EXISTS(SELECT 1 FROM workbench_tabs w
             WHERE w.project_id=c.project_id AND w.id=c.id AND w.pinned=1)
             AND NOT EXISTS(SELECT 1 FROM chat_lineage l JOIN chats k
                              ON k.project_id=l.child_project_id AND k.id=l.child_chat_id
                            WHERE l.parent_project_id=c.project_id AND l.parent_chat_id=c.id
                              AND k.updated_at>={cutoff})"
        ),
    }
}

const ARCHIVED: &str = "NOT EXISTS(SELECT 1 FROM chat_tabs t WHERE t.chat_id=c.id)
    AND NOT EXISTS(SELECT 1 FROM workbench_tabs w WHERE w.project_id=c.project_id AND w.id=c.id)";

#[derive(Debug)]
pub struct CleanupOutcome {
    pub deleted: Vec<String>,
    pub refusal: Option<AppError>,
}

pub fn clean_up(
    database: &Database,
    project: &str,
    scope: CleanupScope,
) -> AppResult<CleanupOutcome> {
    validate_chat_identifier("Project ID", project)?;
    admit_project(&database.connection(), project, scope, true)?;
    let mut deleted = Vec::new();
    let stopped = (|| -> AppResult<()> {
        loop {
            let page = chat_page(&database.connection(), project, scope, true, PAGE)?;
            if page.is_empty() {
                break;
            }
            for chat in page {
                purge_chats(database, project, &[&chat], |connection| {
                    admit_chat(connection, project, &chat, scope)
                })?;
                deleted.push(chat);
            }
        }
        if scope == CleanupScope::Project {
            forget_project(database, project)?;
        } else if scope == CleanupScope::Archived
            && !chat_page(&database.connection(), project, scope, false, 1)?.is_empty()
        {
            return refuse("Archived chats with open forks were kept; delete the forks first");
        }

        Ok(())
    })()
    .err();
    match stopped {
        Some(error) if deleted.is_empty() => Err(error),
        refusal => Ok(CleanupOutcome { deleted, refusal }),
    }
}

fn chat_page(
    connection: &Connection,
    project: &str,
    scope: CleanupScope,
    leaves_only: bool,
    limit: i64,
) -> AppResult<Vec<String>> {
    let archived = scope_condition(scope);
    let leaves = if leaves_only {
        "NOT EXISTS(SELECT 1 FROM chat_lineage l
           WHERE l.parent_project_id=c.project_id AND l.parent_chat_id=c.id)"
    } else {
        "1"
    };
    connection.values(
        &format!(
            "SELECT c.id FROM chats c WHERE c.project_id=?1 AND {archived} AND {leaves}
             ORDER BY c.id LIMIT ?2"
        ),
        params![project, limit],
    )
}

fn admit_project(
    connection: &Connection,
    project: &str,
    scope: CleanupScope,
    settled: bool,
) -> AppResult<()> {
    let kind: Option<String> =
        connection.maybe("SELECT kind FROM projects WHERE id=?1", [project], |row| {
            row.get(0)
        })?;
    match kind.as_deref() {
        None => return refuse("Project does not exist"),
        Some("user") => {}
        Some(_) if scope == CleanupScope::Project => {
            return refuse("Only a user Project can be removed");
        }
        Some(_) => {}
    }
    let pending_trash: bool = connection.value(
        "SELECT EXISTS(SELECT 1 FROM resource_trash_intents WHERE project_id=?1)",
        [project],
    )?;
    if pending_trash && scope == CleanupScope::Project {
        return refuse("A move to Trash in this Project is still being recovered; try again");
    }
    let archived = scope_condition(scope);
    let (running, unsettled): (bool, bool) = connection.one(
        &format!(
            "SELECT
                   EXISTS(SELECT 1 FROM turns u
                   JOIN chats c ON c.project_id=u.project_id AND c.id=u.chat_id
                          WHERE u.project_id=?1 AND u.terminal_at IS NULL AND {archived}),
                   EXISTS(SELECT 1 FROM session_runtime_epochs e
                   JOIN chats c ON c.project_id=e.project_id AND c.id=e.chat_id
                          WHERE e.project_id=?1
                                  AND e.state IN ('starting','running','terminating')
                                  AND {archived})"
        ),
        [project],
        |row| row.try_into(),
    )?;
    let refusal = match (scope, running, settled && unsettled) {
        (CleanupScope::Archived | CleanupScope::Stale(_), true, _) => {
            ChatRuntimeRelease::TurnRunning.message("deleting")
        }
        (CleanupScope::Archived | CleanupScope::Stale(_), _, true) => {
            ChatRuntimeRelease::Unsettled.message("deleting")
        }
        (CleanupScope::Project, true, _) => {
            "Stop the running turns in this Project before removing it".into()
        }
        (CleanupScope::Project, _, true) => {
            "This Project's agents are still shutting down; try removing it again".into()
        }
        _ => return Ok(()),
    };
    refuse(refusal)
}

fn admit_chat(
    connection: &Connection,
    project: &str,
    chat: &str,
    scope: CleanupScope,
) -> AppResult<()> {
    let archived = scope_condition(scope);
    let admitted: bool = connection.value(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM chats c
                    WHERE c.project_id=?1 AND c.id=?2 AND {archived})
                   AND NOT EXISTS(SELECT 1 FROM turns
                   WHERE project_id=?1 AND chat_id=?2 AND terminal_at IS NULL)
                   AND NOT EXISTS(SELECT 1 FROM session_runtime_epochs
                   WHERE project_id=?1 AND chat_id=?2
                                  AND state IN ('starting','running','terminating'))"
        ),
        params![project, chat],
    )?;
    if admitted {
        Ok(())
    } else {
        refuse("A Chat changed while old data was being removed; try again")
    }
}

fn forget_project(database: &Database, project: &str) -> AppResult<()> {
    database.change(|transaction| {
        let kept: bool = transaction.value(
            "SELECT EXISTS(SELECT 1 FROM chats WHERE project_id=?1)
                 OR EXISTS(SELECT 1 FROM resource_trash_intents WHERE project_id=?1)",
            [project],
        )?;
        if kept {
            return refuse("The Project changed while it was being removed; try again");
        }
        transaction.run(
            "UPDATE app_state SET active_project_id=NULL WHERE active_project_id=?1",
            [project],
        )?;
        transaction.run(
            "DELETE FROM acp_project_usage WHERE project_id=?1",
            [project],
        )?;
        transaction.run(
            "DELETE FROM projects WHERE id=?1 AND kind='user'",
            [project],
        )?;
        Ok(())
    })
}
