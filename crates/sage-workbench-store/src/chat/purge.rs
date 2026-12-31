use rusqlite::{Connection, Transaction, params};
use sage_core::error::{AppError, AppResult, refuse};
use sage_db::error::SqliteResultExt;
use sage_db::query::Query;

use sage_db::database::Database;

pub(crate) const HISTORY_GUARDS: [&str; 9] = [
    "deny_activity_delete",
    "deny_agent_session_delete",
    "deny_chat_delete",
    "deny_chat_lineage_delete",
    "deny_fact_delete",
    "deny_item_delete",
    "deny_runtime_epoch_delete",
    "deny_server_request_delete",
    "deny_turn_delete",
];

const BY_OWNER: &str = "project_id=?1 AND chat_id=?2";
const BY_SESSION: &str = "session_id IN (SELECT id FROM agent_sessions
            WHERE project_id=?1 AND chat_id=?2) AND project_id=?1 AND chat_id=?2";
const BY_CHAT_SESSION: &str =
    "session_id IN (SELECT id FROM agent_sessions WHERE project_id=?1 AND chat_id=?2)";

const BY_CHILD_TRANSCRIPT: &str = "native_child_thread_id IN (
            SELECT native_child_thread_id FROM acp_child_thread_transcripts
            WHERE project_id=?1 AND chat_id=?2)";

const CHAT_ROWS: [(&str, &str); 19] = [
    ("acp_child_thread_states", BY_OWNER),
    ("acp_child_thread_items", BY_CHILD_TRANSCRIPT),
    ("acp_child_thread_turns", BY_CHILD_TRANSCRIPT),
    ("acp_child_thread_meta", BY_CHILD_TRANSCRIPT),
    ("acp_child_thread_transcripts", BY_OWNER),
    ("acp_child_thread_bindings", BY_OWNER),
    ("acp_child_thread_owners", BY_OWNER),
    ("acp_turn_usage_snapshots", BY_OWNER),
    ("acp_turn_terminal_reasons", BY_SESSION),
    ("chat_queued_prompts", BY_OWNER),
    ("server_requests", BY_OWNER),
    ("session_facts", BY_OWNER),
    ("session_activities", BY_OWNER),
    ("items", BY_OWNER),
    ("turns", BY_OWNER),
    ("acp_turn_workspace_changes", BY_CHAT_SESSION),
    ("session_runtime_epochs", BY_OWNER),
    ("chat_session_heads", BY_OWNER),
    ("chat_lineage", "child_project_id=?1 AND child_chat_id=?2"),
];
const SESSION_AND_CHAT_ROWS: [(&str, &str); 9] = [
    ("acp_session_usage", BY_SESSION),
    ("agent_sessions", BY_OWNER),
    ("chat_tabs", BY_OWNER),
    (
        "workbench_tabs",
        "project_id=?1 AND (id=?2 OR (kind='browser' AND json_extract(metadata_json,'$.ownerChatId')=?2))",
    ),
    (
        "delegated_subthreads",
        "project_id=?1 AND (child_chat_id=?2 OR parent_chat_id=?2 OR root_chat_id=?2)",
    ),
    ("delegation_requests", "project_id=?1 AND parent_chat_id=?2"),
    (
        "delegation_wakes",
        "project_id=?1 AND (parent_chat_id=?2 OR root_chat_id=?2)",
    ),
    (
        "delegation_root_counters",
        "project_id=?1 AND root_chat_id=?2",
    ),
    ("chats", "project_id=?1 AND id=?2"),
];

pub(crate) struct CommittedPurge {
    pub(crate) deleted_chats: Vec<String>,
    pub(crate) image_ids: Vec<String>,
}

pub(crate) fn purge_chats(
    database: &Database,
    project: &str,
    chats: &[&str],
    admit: impl Fn(&Connection) -> AppResult<()>,
) -> AppResult<()> {
    let committed = purge_chats_in_db(database, project, chats, admit)?;
    cleanup_purged_sidecars(database, project, &committed);
    crate::private_chat::cleanup_empty(database);
    Ok(())
}

pub(crate) fn plan_purge_targets(
    connection: &Connection,
    project: &str,
    chats: &[&str],
) -> AppResult<Vec<(String, Vec<String>)>> {
    let mut targets = Vec::new();
    for chat in chats {
        let descendants: Vec<String> = connection.values(
            "SELECT child_chat_id FROM delegated_subthreads
             WHERE project_id=?1 AND (parent_chat_id=?2 OR root_chat_id=?2)
             ORDER BY depth DESC, created_at DESC",
            params![project, chat],
        )?;
        for target in descendants
            .into_iter()
            .chain(std::iter::once((*chat).to_owned()))
        {
            let image_ids: Vec<String> = connection.values(
                "SELECT id FROM chat_image_artifacts WHERE project_id=?1 AND chat_id=?2",
                params![project, target],
            )?;
            targets.push((target, image_ids));
        }
    }
    Ok(targets)
}

pub(crate) fn purge_chats_in_db(
    database: &Database,
    project: &str,
    chats: &[&str],
    admit: impl Fn(&Connection) -> AppResult<()>,
) -> AppResult<CommittedPurge> {
    admit(&database.connection())?;
    history_guards(&database.connection())?;
    let (image_ids, deleted_chats) = database.change(|transaction| {
        admit(transaction)?;
        transaction
            .pragma_update(None, "defer_foreign_keys", true)
            .db()?;
        let guards = history_guards(transaction)?;
        for (name, _) in &guards {
            transaction.script(&format!("DROP TRIGGER \"{name}\""))?;
        }
        let (mut images, mut deleted_chats) = (Vec::new(), Vec::new());
        for chat in chats {
            let descendants = delegated_descendants(transaction, project, chat)?;
            ensure_no_active_descendants(transaction, project, chat)?;
            for child in &descendants {
                transaction.run(
                    "UPDATE delegated_subthreads
                         SET lifecycle='orphaned', state_reason='parentDeleted',
                             wait_reason=NULL, offered_wake_id=NULL, initial_prompt=NULL
                         WHERE project_id=?1 AND child_chat_id=?2",
                    params![project, child],
                )?;
            }
            deleted_chats.extend(descendants);
            deleted_chats.push((*chat).to_owned());
        }
        for chat in &deleted_chats {
            images.extend(transaction.values::<String>(
                "DELETE FROM chat_image_artifacts WHERE project_id=?1 AND chat_id=?2
                 RETURNING id",
                [project, chat],
            )?);
            delete_chat_rows(transaction, project, chat)?;
        }
        for (_, sql) in guards {
            transaction.script(&sql)?;
        }
        let _ = sage_acp_store::sync_dirty_thread_summaries_in(transaction, 64);
        AppResult::Ok((images, deleted_chats))
    })?;
    database.bump_items_change_epoch();
    Ok(CommittedPurge {
        deleted_chats,
        image_ids,
    })
}

pub(crate) fn cleanup_purged_sidecars(
    database: &Database,
    project: &str,
    committed: &CommittedPurge,
) {
    remove_image_files(database, &committed.image_ids);
    for chat in &committed.deleted_chats {
        let _ = database.chat_search_index().delete_chat(project, chat);
    }
    if !committed.deleted_chats.is_empty() {
        let pairs: Vec<(&str, &str)> = committed
            .deleted_chats
            .iter()
            .map(|chat| (project, chat.as_str()))
            .collect();
        if let Err(err) = database.artifacts().purge_chats(&pairs) {
            tracing::warn!(
                project_id = %project,
                chat_count = pairs.len(),
                error = %err,
                "failed to purge artifacts for deleted chats"
            );
        }
    }
}

pub(crate) fn remove_image_files(database: &Database, ids: &[String]) {
    let Ok(root) = database.image_artifact_root() else {
        return;
    };
    for id in ids {
        if uuid::Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == *id) {
            for extension in ["full", "thumb"] {
                let _ = sage_images::remove_image_file(&root.join(format!("{id}.{extension}")));
            }
        }
    }
}

fn delete_rows(
    transaction: &Transaction<'_>,
    project: &str,
    chat: &str,
    rows: &[(&str, &str)],
) -> AppResult<()> {
    for (table, scope) in rows {
        transaction.run(
            &format!("DELETE FROM {table} WHERE {scope}"),
            params![project, chat],
        )?;
    }
    Ok(())
}

fn delete_chat_rows(transaction: &Transaction<'_>, project: &str, chat: &str) -> AppResult<()> {
    delete_rows(transaction, project, chat, &CHAT_ROWS)?;
    let charge = transaction.one(
        &format!(
            "SELECT COUNT(*),COALESCE(SUM(turn_count),0),COALESCE(SUM(item_count),0),
                    COALESCE(SUM(item_bytes),0),COALESCE(SUM(fact_count),0),
                    COALESCE(SUM(fact_bytes),0),COALESCE(SUM(payload_bytes),0)
             FROM acp_session_usage WHERE {BY_SESSION}"
        ),
        [project, chat],
        |row| {
            let mut charge = [0; 7];
            for (index, sum) in charge.iter_mut().enumerate() {
                *sum = row.get(index)?;
            }
            Ok(charge)
        },
    )?;
    delete_rows(transaction, project, chat, &SESSION_AND_CHAT_ROWS)?;
    release_usage(transaction, project, charge)?;
    let fallback: Option<String> = transaction.maybe(
        "SELECT id FROM workbench_tabs
            WHERE project_id=?1 AND kind='chat' AND id NOT IN (SELECT id FROM workbench_tabs
            WHERE project_id=?1 AND json_extract(metadata_json,'$.ephemeral')=1)
            ORDER BY position LIMIT 1",
        [project],
        |row| row.get(0),
    )?;
    transaction.run(
        "UPDATE project_layouts SET active_tab_id=?3 WHERE project_id=?1 AND active_tab_id=?2",
        params![project, chat, fallback],
    )?;
    Ok(())
}

fn release_usage(transaction: &Transaction<'_>, project: &str, charge: [i64; 7]) -> AppResult<()> {
    let [sessions, turns, items, _, facts, _, payload_bytes] = charge;
    let project_rows = transaction.run(
        "UPDATE acp_project_usage SET chat_count=chat_count-1,session_count=session_count-?2,
           turn_count=turn_count-?3,item_count=item_count-?4,fact_count=fact_count-?5,
           payload_bytes=payload_bytes-?6,revision=revision+1
         WHERE project_id=?1",
        params![project, sessions, turns, items, facts, payload_bytes],
    )?;
    let store_rows = transaction.run(
        "UPDATE acp_store_usage SET chat_count=chat_count-1,session_count=session_count-?1,
           turn_count=turn_count-?2,item_count=item_count-?3,item_bytes=item_bytes-?4,
           fact_count=fact_count-?5,fact_bytes=fact_bytes-?6,
           shared_payload_bytes=shared_payload_bytes-?7,revision=revision+1
         WHERE singleton=1",
        charge,
    )?;
    if project_rows != 1 || store_rows != 1 {
        return refuse("Chat usage ledger is missing; the Chat was not deleted");
    }
    Ok(())
}

fn ensure_no_active_descendants(
    transaction: &Transaction<'_>,
    project: &str,
    chat: &str,
) -> AppResult<()> {
    let has_active: bool = transaction.value(
        "SELECT EXISTS(
           SELECT 1 FROM delegated_subthreads d
           WHERE d.project_id=?1 AND (d.parent_chat_id=?2 OR d.root_chat_id=?2)
             AND (
               d.lifecycle IN ('queued','starting','running','waiting')
               OR (
                 d.lifecycle <> 'orphaned'
                 AND EXISTS(
                   SELECT 1 FROM turns t
                   WHERE t.project_id=d.project_id AND t.chat_id=d.child_chat_id
                     AND t.state NOT IN ('completed','interrupted','cancelled','failed','deliveryUnknown')
                 )
               )
             )
         )",
        params![project, chat],
    )?;
    if has_active {
        return refuse("Cancel active delegated sub-agents before deleting this Chat");
    }
    Ok(())
}

fn delegated_descendants(
    transaction: &Transaction<'_>,
    project: &str,
    chat: &str,
) -> AppResult<Vec<String>> {
    transaction.values::<String>(
        "SELECT child_chat_id FROM delegated_subthreads
             WHERE project_id=?1 AND (parent_chat_id=?2 OR root_chat_id=?2)
             ORDER BY depth DESC, created_at DESC",
        params![project, chat],
    )
}

fn history_guards(connection: &Connection) -> AppResult<Vec<(&'static str, String)>> {
    HISTORY_GUARDS
        .into_iter()
        .map(|name| {
            connection
                .maybe(
                    "SELECT sql FROM sqlite_schema WHERE type='trigger' AND name=?1",
                    [name],
                    |row| row.get::<_, String>(0),
                )?
                .map(|sql| (name, sql))
                .ok_or_else(|| {
                    AppError::InvalidRequest(format!(
                        "immutable history guard {name} is missing; Chat deletion refused"
                    ))
                })
        })
        .collect()
}
