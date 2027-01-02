use super::{
    AcpStore, StoreCommit, StoreError, StoreMutation, StoreMutationResult,
    adapter_batch::apply_adapter_inbound_batch_in, collect_provider_turn_spends, commit_batch,
    rows::Rows,
};

pub struct DatabaseAcpStore {
    pub(super) database: sage_db::database::Database,
}

impl AcpStore for DatabaseAcpStore {
    fn commit(&mut self, batch: &[StoreMutation]) -> Result<StoreCommit, StoreError> {
        let mut connection = self
            .database
            .write_connection()
            .map_err(|_| StoreError::Corrupt("storage recovery required"))?;
        let committed = commit_batch(&mut connection, batch)?;
        let (spends, indexed_items) = match batch {
            [StoreMutation::AdapterInboundBatch(command)] => (
                collect_provider_turn_spends(&connection, command),
                collect_terminal_text_items(&connection, command),
            ),
            _ => (Vec::new(), Vec::new()),
        };
        drop(connection);
        self.record_spends(&spends);
        self.record_search_items(&indexed_items);
        Ok(committed)
    }

    fn commit_group(
        &mut self,
        batches: &[&[StoreMutation]],
    ) -> Vec<Result<StoreCommit, StoreError>> {
        let can_group = |batch: &&[StoreMutation]| {
            matches!(
                batch,
                [StoreMutation::AdapterInboundBatch(_)] | [StoreMutation::SessionNotice(_)]
            )
        };
        if batches.len() <= 1 || !batches.iter().all(can_group) {
            return batches.iter().map(|batch| self.commit(batch)).collect();
        }
        let mut connection = match self.database.write_connection() {
            Ok(connection) => connection,
            Err(_) => {
                return batches
                    .iter()
                    .map(|_| Err(StoreError::Corrupt("storage recovery required")))
                    .collect();
            }
        };
        let transaction =
            match connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate) {
                Ok(tx) => tx,
                Err(error) => {
                    tracing::warn!(
                        %error,
                        batch_count = batches.len(),
                        "group commit BEGIN IMMEDIATE failed"
                    );
                    let sqlite_err = match error {
                        rusqlite::Error::SqliteFailure(sqlite, msg) => Some((sqlite, msg)),
                        _ => None,
                    };
                    return batches
                        .iter()
                        .map(|_| match &sqlite_err {
                            Some((sqlite, msg)) => Err(StoreError::Database(
                                rusqlite::Error::SqliteFailure(*sqlite, msg.clone()),
                            )),
                            None => Err(StoreError::CommitUnknown),
                        })
                        .collect();
                }
            };
        let mut outcomes = Vec::with_capacity(batches.len());
        let mut spends = Vec::new();
        let mut indexed_items = Vec::new();
        for batch in batches {
            let outcome = match transaction.execute_batch("SAVEPOINT group_batch") {
                Ok(()) => {
                    let applied = match batch {
                        [StoreMutation::AdapterInboundBatch(command)] => {
                            apply_adapter_inbound_batch_in(&transaction, command).map(|mutation| {
                                spends.extend(collect_provider_turn_spends(&transaction, command));
                                indexed_items
                                    .extend(collect_terminal_text_items(&transaction, command));
                                StoreCommit {
                                    projection_revision: mutation.projection_revision,
                                    results: vec![StoreMutationResult::AdapterBatch(mutation)],
                                }
                            })
                        }
                        [StoreMutation::SessionNotice(command)] => {
                            super::session_notice::record_session_notice_in(&transaction, command)
                                .map(|revision| StoreCommit {
                                    projection_revision: revision,
                                    results: vec![StoreMutationResult::Notice(revision)],
                                })
                        }
                        _ => unreachable!("checked above"),
                    };
                    match applied {
                        Ok(commit) => {
                            match transaction.execute_batch("RELEASE SAVEPOINT group_batch") {
                                Ok(()) => Ok(commit),
                                Err(_) => Err(StoreError::CommitUnknown),
                            }
                        }
                        Err(error) => {
                            let _ = transaction.execute_batch(
                                "ROLLBACK TO SAVEPOINT group_batch; RELEASE SAVEPOINT group_batch",
                            );
                            Err(error)
                        }
                    }
                }
                Err(error) => Err(StoreError::from(error)),
            };
            outcomes.push(outcome);
        }
        if let Err(error) = transaction.commit() {
            // Only retry individually when SQLite cleanly rolled back on a
            // deterministic non-I/O error (busy/locked/constraint). I/O or
            // disk-full failures remain CommitUnknown so uncertain commits are
            // never masked.
            let safe_to_retry = connection.is_autocommit()
                && matches!(
                    error,
                    rusqlite::Error::SqliteFailure(sqlite, _)
                        if matches!(
                            sqlite.code,
                            rusqlite::ErrorCode::DatabaseBusy
                                | rusqlite::ErrorCode::DatabaseLocked
                                | rusqlite::ErrorCode::ConstraintViolation
                        )
                );
            if safe_to_retry {
                tracing::warn!(
                    %error,
                    batch_count = batches.len(),
                    "group commit rolled back; retrying each batch individually"
                );
                drop(connection);
                return batches.iter().map(|batch| self.commit(batch)).collect();
            }
            return outcomes
                .into_iter()
                .map(|outcome| match outcome {
                    Ok(_) => Err(StoreError::CommitUnknown),
                    Err(error) => Err(error),
                })
                .collect();
        }
        drop(connection);
        self.record_spends(&spends);
        self.record_search_items(&indexed_items);
        outcomes
    }
}

impl super::DatabaseAcpStore {
    pub fn new(database: sage_db::database::Database) -> Self {
        Self { database }
    }

    fn record_spends(&self, spends: &[sage_db::provider_usage::TurnSpendInput]) {
        if spends.is_empty() {
            return;
        }
        let usage = self.database.provider_usage();
        for spend in spends {
            if let Err(error) = usage.record_turn_spend(spend) {
                tracing::warn!(%error, "failed to record provider turn spend");
            }
        }
    }

    fn record_search_items(&self, items: &[sage_db::chat_search_index::IndexedChatItem]) {
        if items.is_empty() {
            return;
        }
        self.database.bump_items_change_epoch();
        if let Err(error) = self.database.chat_search_index().upsert_items_batch(items) {
            tracing::warn!(%error, count = items.len(), "failed to index finished chat items for search");
        }
    }
}

fn collect_terminal_text_items(
    connection: &rusqlite::Connection,
    command: &super::AdapterInboundBatchCommand,
) -> Vec<sage_db::chat_search_index::IndexedChatItem> {
    use rusqlite::params;
    use sage_acp_protocol::intent::NormalizedPayload;

    let mut out = Vec::new();
    for event in command.events() {
        let super::AdapterInboundEvent::Item(item) = event else {
            continue;
        };
        if !item.lifecycle.is_terminal() || item.activity_id.is_some() {
            continue;
        }
        let text = match &item.payload {
            NormalizedPayload::Text { text, .. } | NormalizedPayload::UserPrompt { text } => {
                text.as_str()
            }
            NormalizedPayload::ExtensionMessage { text, .. } => text.as_str(),
            _ => continue,
        };
        let row: Option<(String, i64, i64)> = connection
            .maybe(
                "SELECT id, created_at, ordinal FROM items
                 WHERE session_id=?1 AND runtime_epoch=?2 AND external_item_id=?3 LIMIT 1",
                params![
                    item.owner.session_id.as_str(),
                    item.owner.runtime_epoch.get() as i64,
                    item.external_item_id.as_str(),
                ],
            )
            .ok()
            .flatten();
        if let Some((item_id, created_at, ordinal)) = row {
            out.push(sage_db::chat_search_index::IndexedChatItem {
                item_id,
                project_id: item.owner.project_id.as_str().to_owned(),
                chat_id: item.owner.chat_id.as_str().to_owned(),
                session_id: item.owner.session_id.as_str().to_owned(),
                turn_id: item.turn_id.as_str().to_owned(),
                created_at,
                ordinal,
                content: text.to_owned(),
            });
        }
    }
    out
}
