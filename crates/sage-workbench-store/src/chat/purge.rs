use rusqlite::{Connection, OptionalExtension, Transaction, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;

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
const BY_SESSION: &str = "session_id IN (SELECT id FROM agent_sessions WHERE project_id=?1 AND chat_id=?2) AND project_id=?1 AND chat_id=?2";
const BY_CHAT_SESSION: &str =
    "session_id IN (SELECT id FROM agent_sessions WHERE project_id=?1 AND chat_id=?2)";

const CHAT_ROWS: [(&str, &str); 15] = [
    ("acp_child_thread_states", BY_OWNER),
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
];
const IMAGE_BATCH: usize = 500;

struct SessionCharge {
    sessions: i64,
    turns: i64,
    items: i64,
    item_bytes: i64,
    facts: i64,
    fact_bytes: i64,
    payload_bytes: i64,
}

pub(crate) trait ChatPurgeStore {
    fn purge_chat(
        &self,
        project: &str,
        chat: &str,
        admit: impl Fn(&Connection) -> AppResult<()>,
    ) -> AppResult<()> {
        self.purge_chats(project, &[chat], admit)
    }

    fn purge_chats(
        &self,
        project: &str,
        chats: &[&str],
        admit: impl Fn(&Connection) -> AppResult<()>,
    ) -> AppResult<()>;
}

impl ChatPurgeStore for Database {
    fn purge_chats(
        &self,
        project: &str,
        chats: &[&str],
        admit: impl Fn(&Connection) -> AppResult<()>,
    ) -> AppResult<()> {
        admit(&self.connection())?;
        history_guards(&self.connection())?;
        let (images, deleted_chats) = {
            let mut connection = self.write_connection()?;
            let transaction = connection.transaction().db()?;
            admit(&transaction)?;
            transaction
                .pragma_update(None, "defer_foreign_keys", true)
                .db()?;
            let guards = history_guards(&transaction)?;
            for (name, _) in &guards {
                transaction
                    .execute_batch(&format!("DROP TRIGGER \"{name}\""))
                    .db()?;
            }
            let (mut images, mut deleted_chats) = (Vec::new(), Vec::new());
            for chat in chats {
                let descendants = delegated_descendants(&transaction, project, chat)?;
                ensure_no_active_descendants(&transaction, project, chat)?;
                for child in &descendants {
                    transaction
                        .execute(
                            "UPDATE delegated_subthreads
                             SET lifecycle='orphaned', state_reason='parentDeleted',
                                 wait_reason=NULL, offered_wake_id=NULL, initial_prompt=NULL
                             WHERE project_id=?1 AND child_chat_id=?2",
                            params![project, child],
                        )
                        .db()?;
                }
                deleted_chats.extend(descendants);
                deleted_chats.push((*chat).to_owned());
            }
            for chat in &deleted_chats {
                images.extend(take_chat_images(&transaction, project, chat, IMAGE_BATCH)?);
                delete_chat_rows(&transaction, project, chat)?;
            }
            for (_, sql) in guards {
                transaction.execute_batch(&sql).db()?;
            }

            transaction.commit().db()?;
            (images, deleted_chats)
        };

        remove_image_files(self, &images);
        for chat in &deleted_chats {
            let _ = self.chat_search_index().delete_chat(project, chat);
        }
        crate::private_chat::cleanup_empty(self);
        Ok(())
    }
}

fn remove_image_files(database: &Database, ids: &[String]) {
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

pub(crate) fn take_chat_images(
    transaction: &Transaction<'_>,
    project: &str,
    chat: &str,
    batch: usize,
) -> AppResult<Vec<String>> {
    let mut select = transaction
        .prepare("SELECT id FROM chat_image_artifacts WHERE project_id=?1 AND chat_id=?2 LIMIT ?3")
        .db()?;
    let mut delete = transaction
        .prepare("DELETE FROM chat_image_artifacts WHERE id=?1")
        .db()?;
    let mut taken = Vec::new();
    loop {
        let ids = select
            .query_map(params![project, chat, batch as i64], |row| {
                row.get::<_, String>(0)
            })
            .db()?
            .collect::<Result<Vec<_>, _>>()
            .db()?;
        if ids.is_empty() {
            return Ok(taken);
        }
        for id in &ids {
            delete.execute([id]).db()?;
        }
        taken.extend(ids);
    }
}

fn delete_chat_rows(transaction: &Transaction<'_>, project: &str, chat: &str) -> AppResult<()> {
    for (table, scope) in CHAT_ROWS {
        transaction
            .execute(
                &format!("DELETE FROM {table} WHERE {scope}"),
                params![project, chat],
            )
            .db()?;
    }

    transaction
        .execute(
            "DELETE FROM chat_lineage WHERE child_project_id=?1 AND child_chat_id=?2",
            params![project, chat],
        )
        .db()?;
    let charge = remaining_session_charge(transaction, project, chat)?;
    for (table, scope) in [
        ("acp_session_usage", BY_SESSION),
        ("agent_sessions", BY_OWNER),
    ] {
        transaction
            .execute(
                &format!("DELETE FROM {table} WHERE {scope}"),
                params![project, chat],
            )
            .db()?;
    }
    transaction
        .execute(
            "DELETE FROM chat_tabs WHERE project_id=?1 AND chat_id=?2",
            params![project, chat],
        )
        .db()?;
    transaction
        .execute(
            "DELETE FROM workbench_tabs WHERE project_id=?1 AND (id=?2 OR (kind='browser' AND json_extract(metadata_json,'$.ownerChatId')=?2))",
            params![project, chat],
        )
        .db()?;
    transaction
        .execute(
            "DELETE FROM delegated_subthreads
             WHERE project_id=?1 AND (child_chat_id=?2 OR parent_chat_id=?2 OR root_chat_id=?2)",
            params![project, chat],
        )
        .db()?;
    transaction
        .execute(
            "DELETE FROM delegation_requests WHERE project_id=?1 AND parent_chat_id=?2",
            params![project, chat],
        )
        .db()?;
    transaction
        .execute(
            "DELETE FROM delegation_wakes
             WHERE project_id=?1 AND (parent_chat_id=?2 OR root_chat_id=?2)",
            params![project, chat],
        )
        .db()?;
    transaction
        .execute(
            "DELETE FROM delegation_root_counters WHERE project_id=?1 AND root_chat_id=?2",
            params![project, chat],
        )
        .db()?;
    transaction
        .execute(
            "DELETE FROM chats WHERE project_id=?1 AND id=?2",
            params![project, chat],
        )
        .db()?;
    release_usage(transaction, project, &charge)?;
    let fallback: Option<String> = transaction.query_row("SELECT id FROM workbench_tabs WHERE project_id=?1 AND kind='chat' AND id NOT IN (SELECT id FROM workbench_tabs WHERE project_id=?1 AND json_extract(metadata_json,'$.ephemeral')=1) ORDER BY position LIMIT 1", [project], |row| row.get(0)).optional().db()?;
    transaction
        .execute(
            "UPDATE project_layouts SET active_tab_id=?3 WHERE project_id=?1 AND active_tab_id=?2",
            params![project, chat, fallback],
        )
        .db()?;
    Ok(())
}

fn remaining_session_charge(
    transaction: &Transaction<'_>,
    project: &str,
    chat: &str,
) -> AppResult<SessionCharge> {
    transaction
        .query_row(
            &format!(
                "SELECT COUNT(*),COALESCE(SUM(turn_count),0),COALESCE(SUM(item_count),0),
                    COALESCE(SUM(item_bytes),0),COALESCE(SUM(fact_count),0),
                    COALESCE(SUM(fact_bytes),0),COALESCE(SUM(payload_bytes),0)
             FROM acp_session_usage WHERE {BY_SESSION}"
            ),
            params![project, chat],
            |row| {
                Ok(SessionCharge {
                    sessions: row.get(0)?,
                    turns: row.get(1)?,
                    items: row.get(2)?,
                    item_bytes: row.get(3)?,
                    facts: row.get(4)?,
                    fact_bytes: row.get(5)?,
                    payload_bytes: row.get(6)?,
                })
            },
        )
        .db()
}

fn release_usage(
    transaction: &Transaction<'_>,
    project: &str,
    charge: &SessionCharge,
) -> AppResult<()> {
    let project_rows = transaction
        .execute(
            "UPDATE acp_project_usage SET chat_count=chat_count-1,session_count=session_count-?2,
           turn_count=turn_count-?3,item_count=item_count-?4,fact_count=fact_count-?5,
           payload_bytes=payload_bytes-?6,revision=revision+1
         WHERE project_id=?1",
            params![
                project,
                charge.sessions,
                charge.turns,
                charge.items,
                charge.facts,
                charge.payload_bytes
            ],
        )
        .db()?;
    let store_rows = transaction
        .execute(
            "UPDATE acp_store_usage SET chat_count=chat_count-1,session_count=session_count-?1,
           turn_count=turn_count-?2,item_count=item_count-?3,item_bytes=item_bytes-?4,
           fact_count=fact_count-?5,fact_bytes=fact_bytes-?6,
           shared_payload_bytes=shared_payload_bytes-?7,revision=revision+1
         WHERE singleton=1",
            params![
                charge.sessions,
                charge.turns,
                charge.items,
                charge.item_bytes,
                charge.facts,
                charge.fact_bytes,
                charge.payload_bytes
            ],
        )
        .db()?;
    if project_rows != 1 || store_rows != 1 {
        return Err(AppError::InvalidRequest(
            "Chat usage ledger is missing; the Chat was not deleted".into(),
        ));
    }
    Ok(())
}

fn ensure_no_active_descendants(
    transaction: &Transaction<'_>,
    project: &str,
    chat: &str,
) -> AppResult<()> {
    let has_active: bool = transaction
        .query_row(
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
            |row| row.get(0),
        )
        .db()?;
    if has_active {
        return Err(AppError::InvalidRequest(
            "Cancel active delegated sub-agents before deleting this Chat".into(),
        ));
    }
    Ok(())
}

fn delegated_descendants(
    transaction: &Transaction<'_>,
    project: &str,
    chat: &str,
) -> AppResult<Vec<String>> {
    let mut stmt = transaction
        .prepare(
            "SELECT child_chat_id FROM delegated_subthreads
             WHERE project_id=?1 AND (parent_chat_id=?2 OR root_chat_id=?2)
             ORDER BY depth DESC, created_at DESC",
        )
        .db()?;
    let rows = stmt
        .query_map(params![project, chat], |row| row.get::<_, String>(0))
        .db()?;
    rows.collect::<Result<Vec<_>, _>>().db()
}

fn history_guards(connection: &Connection) -> AppResult<Vec<(&'static str, String)>> {
    HISTORY_GUARDS
        .into_iter()
        .map(|name| {
            connection
                .query_row(
                    "SELECT sql FROM sqlite_schema WHERE type='trigger' AND name=?1",
                    [name],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .db()?
                .map(|sql| (name, sql))
                .ok_or_else(|| {
                    AppError::InvalidRequest(format!(
                        "immutable history guard {name} is missing; Chat deletion refused"
                    ))
                })
        })
        .collect()
}
