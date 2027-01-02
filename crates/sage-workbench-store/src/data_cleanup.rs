use std::collections::HashSet;

use rusqlite::{Connection, params};
use sage_core::error::{AppError, AppResult, refuse};
use sage_db::{database::Database, query::Query};

use crate::{
    chat::purge::{cleanup_purged_sidecars, plan_purge_targets, purge_chats, purge_chats_in_db},
    chat_rows::validate_chat_identifier,
    settings_store::{PendingSidecarPurge, SettingsStore},
};
use sage_acp_core::ChatRuntimeRelease;

const PAGE: i64 = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CleanupScope {
    Archived,

    Project,

    Stale(i64),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CleanupOptions {
    pub skip_chats_with_unsent_work: bool,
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
    clean_up_inner(database, None, project, scope, CleanupOptions::default())
}

/// Crash-recoverable multi-store cleanup that records pending sidecar intents in
/// `settings` before committing `sage.db`, rechecks active/pinned/dirty/linked
/// state right before each commit, purges sidecars + `archived_thread_chats`,
/// and clears the intent only after every store succeeds (#1431).
pub fn clean_up_with_recovery(
    database: &Database,
    settings: &SettingsStore,
    project: &str,
    scope: CleanupScope,
    options: CleanupOptions,
) -> AppResult<CleanupOutcome> {
    clean_up_inner(database, Some(settings), project, scope, options)
}

fn clean_up_inner(
    database: &Database,
    settings: Option<&SettingsStore>,
    project: &str,
    scope: CleanupScope,
    options: CleanupOptions,
) -> AppResult<CleanupOutcome> {
    validate_chat_identifier("Project ID", project)?;
    admit_project(&database.connection(), project, scope, true)?;
    let unsent_chats: HashSet<String> = match (settings, options.skip_chats_with_unsent_work) {
        (Some(settings), true) => settings
            .unsent_work()?
            .into_iter()
            .filter(|row| row.body.as_deref().is_some_and(|b| !b.is_empty()))
            .map(|row| row.chat_id)
            .collect(),
        _ => HashSet::new(),
    };
    let mut skipped_unsent: HashSet<String> = HashSet::new();
    let mut deleted = Vec::new();
    let stopped = (|| -> AppResult<()> {
        loop {
            let page = chat_page(&database.connection(), project, scope, true, PAGE)?;
            let candidates: Vec<String> = page
                .into_iter()
                .filter(|chat| {
                    if unsent_chats.contains(chat) {
                        skipped_unsent.insert(chat.clone());
                        false
                    } else {
                        true
                    }
                })
                .collect();
            if candidates.is_empty() {
                break;
            }
            for chat in candidates {
                if let Some(settings) = settings {
                    purge_one_with_journal(database, settings, project, &chat, scope)?;
                } else {
                    purge_chats(database, project, &[&chat], |connection| {
                        admit_chat(connection, project, &chat, scope)
                    })?;
                }
                deleted.push(chat);
            }
        }
        if scope == CleanupScope::Project {
            forget_project(database, project)?;
        } else if scope == CleanupScope::Archived
            && chat_page(&database.connection(), project, scope, false, PAGE)?
                .into_iter()
                .any(|id| !skipped_unsent.contains(&id))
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

fn purge_one_with_journal(
    database: &Database,
    settings: &SettingsStore,
    project: &str,
    chat: &str,
    scope: CleanupScope,
) -> AppResult<()> {
    let planned = {
        let connection = database.read_connection();
        plan_purge_targets(&connection, project, &[chat])?
    };
    let journal_entries: Vec<PendingSidecarPurge> = planned
        .into_iter()
        .map(|(chat_id, image_ids)| PendingSidecarPurge {
            project_id: project.to_owned(),
            chat_id,
            image_ids,
            created_at: 0,
        })
        .collect();
    settings.record_pending_sidecar_purges(&journal_entries)?;
    let committed = match purge_chats_in_db(database, project, &[chat], |connection| {
        admit_chat(connection, project, chat, scope)
    }) {
        Ok(committed) => committed,
        Err(err) => {
            let pairs: Vec<(&str, &str)> = journal_entries
                .iter()
                .map(|entry| (entry.project_id.as_str(), entry.chat_id.as_str()))
                .collect();
            let _ = settings.clear_pending_sidecar_purges(&pairs);
            return Err(err);
        }
    };
    cleanup_purged_sidecars(database, project, &committed);
    let deleted_refs: Vec<&str> = committed.deleted_chats.iter().map(String::as_str).collect();
    let _ = settings.forget_archived_chats(&deleted_refs);
    let clear_pairs: Vec<(&str, &str)> = committed
        .deleted_chats
        .iter()
        .map(|id| (project, id.as_str()))
        .collect();
    settings.clear_pending_sidecar_purges(&clear_pairs)?;
    crate::private_chat::cleanup_empty(database);
    Ok(())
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
    let extra_guards = if scope == CleanupScope::Project {
        ""
    } else {
        " AND NOT EXISTS(SELECT 1 FROM workbench_tabs w
                         WHERE w.project_id=?1 AND w.id=?2 AND (w.pinned=1 OR w.dirty=1))
          AND NOT EXISTS(SELECT 1 FROM chat_queued_prompts
                         WHERE project_id=?1 AND chat_id=?2)
          AND NOT EXISTS(SELECT 1 FROM workbench_tabs w
                         WHERE w.project_id=?1 AND w.kind='chat'
                           AND json_extract(w.metadata_json,'$.parentChatId')=?2)
          AND NOT EXISTS(SELECT 1 FROM chat_lineage
                         WHERE parent_project_id=?1 AND parent_chat_id=?2)"
    };
    let admitted: bool = connection.value(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM chats c
                    WHERE c.project_id=?1 AND c.id=?2 AND {archived})
                   AND NOT EXISTS(SELECT 1 FROM turns
                   WHERE project_id=?1 AND chat_id=?2 AND terminal_at IS NULL)
                   AND NOT EXISTS(SELECT 1 FROM session_runtime_epochs
                   WHERE project_id=?1 AND chat_id=?2
                                  AND state IN ('starting','running','terminating')){extra_guards}"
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
