pub(crate) mod activation_outcome;
pub(crate) mod activity_ingress;
pub(crate) mod adapter_batch;
pub(crate) mod agent_writes;
pub(crate) mod browser_operations;
#[cfg(test)]
mod browser_permission_tests;
pub(crate) mod cancel;
pub(crate) mod catalog_capabilities;
pub(crate) mod chat_fork;
pub(crate) mod child_transcript;
pub(crate) mod commands;
pub(crate) mod database_store;
pub(crate) mod edit_disposition;
pub(crate) mod facts;
pub(crate) mod harness_turn;
pub(crate) mod title_attempt;
pub(crate) use harness_turn::prompted_turn;
pub(crate) mod history;
pub(crate) mod history_activities;
pub(crate) mod history_cursor;
pub(crate) mod history_items;
pub(crate) mod history_sessions;
pub(crate) mod item_ingress;
pub(crate) mod item_usage;
pub(crate) mod kept_answers;
pub(crate) mod legacy_welcome;
pub(crate) mod mutations;
pub(crate) mod native_import;
pub(crate) mod paging;
pub(crate) mod permission_item;
pub(crate) mod projection_decode;
pub(crate) mod projection_delta;
pub(crate) mod prompt_images;
pub(crate) mod prompt_metadata;
pub(crate) mod queries;
pub(crate) mod renderer_recreation;
#[cfg(test)]
pub(crate) use projection_decode::decode_payload;
pub(crate) mod repository_pause;
pub(crate) mod request_identity;
pub(crate) mod request_terminal;
pub(crate) mod requests;
pub(crate) mod residency;
pub(crate) mod rewind;
pub(crate) mod send;
pub(crate) mod service_queries;
pub(crate) mod session_close;
pub(crate) mod session_duplicates;
pub(crate) mod session_head;
pub(crate) mod session_notice;
pub(crate) mod session_restart;
pub(crate) mod session_resume;
pub(crate) mod session_surface;
pub(crate) mod session_switch;
pub(crate) use session_notice::SessionNoticeCommand;
pub(crate) mod sessions;
pub(crate) mod snapshots;
pub(crate) mod state;
pub(crate) mod store_error;
pub(crate) mod terminal;
pub(crate) mod terminal_reason;
pub(crate) mod terminalize;
pub(crate) mod turn_activity_facts;
pub(crate) mod turn_admission;
pub(crate) mod turn_undo;
pub(crate) mod workspace_queries;
pub(crate) mod workspace_settle;

use serde::{Deserialize, Serialize};

use sage_acp_core::Prompt;
use sage_acp_protocol::lifecycle::SessionState;
use sage_acp_protocol::{
    contract::{
        ClientIntentId, EntityRevision, ProjectGeneration, ProjectionRevision, RuntimeEpoch,
        SageAgentSessionId, SageChatId, SageItemId, SageProjectId, SageServerRequestId, SageTurnId,
    },
    lifecycle::{DeliveryState, ServerRequestState, TurnState, TurnTerminalOutcome},
};

type StartDuplicateRow = (
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    i64,
    i64,
);

pub(crate) use activation_outcome::fail_activation;
pub(crate) use activation_outcome::{
    AbortActivationCommand, CompleteActivationCommand, FailActivationCommand, abort_activation,
    complete_activation,
};
pub(crate) use activity_ingress::ActivityIngressCommand;
#[cfg(test)]
pub(crate) use adapter_batch::apply_adapter_inbound_batch;
pub(crate) use adapter_batch::collect_provider_turn_spends;
#[cfg(test)]
pub(crate) use adapter_batch::{
    AdapterActivityItemCommand, TurnTerminalReasonCommand, TurnUsageSnapshotCommand,
};
pub(crate) use adapter_batch::{
    AdapterBatchMutation, AdapterInboundBatchCommand, AdapterInboundEvent, AdapterStoreOwner,
    AdapterTurnCursor, ChildLiveItemCommand,
};
pub(crate) use cancel::begin_cancel;
#[cfg(test)]
pub(crate) use cancel::turn_is_terminal;
#[cfg(test)]
pub(crate) use commands::prepare_turn;
pub(crate) use commands::{lookup_active_turn, lookup_prepared_turn};
#[cfg(test)]
pub(crate) use facts::hex_digest;
pub(crate) use facts::next_projection_revision;

pub fn load_chat_page(
    connection: &rusqlite::Connection,
    project_id: sage_acp_protocol::contract::SageProjectId,
    chat_id: sage_acp_protocol::contract::SageChatId,
    cursor: Option<sage_acp_protocol::intent::PageCursor>,
) -> Result<crate::projection::AcpChatPage, StoreError> {
    history::load_page(connection, project_id, chat_id, cursor, 0, None)
}
pub(crate) use item_ingress::{EncodedItemPayload, ItemIngressCommand};
pub(crate) use mutations::{StoreMutation, StoreMutationResult};
pub(crate) use paging::{RecoveryCandidate, load_recovery_candidates};
pub(crate) use request_terminal::apply_request_state;
#[cfg(test)]
pub(crate) use requests::DenyOnlyPermissionJournal;
pub(crate) use requests::receive_permission_request;
pub(crate) use residency::ParkSessionCommand;
#[cfg(test)]
pub(crate) use residency::park_session_after_zero_process_in as park_session_after_zero_process;
pub(crate) use send::parse_turn_state;
#[cfg(test)]
pub(crate) use send::{begin_send, record_send_observation};
pub(crate) use session_close::{
    FinalizeCloseCommand, close_session, finalize_close_after_zero_process,
};
pub(crate) use session_surface::SessionEventCommand;
pub(crate) use sessions::{
    ActivateSessionCommand, CloseSessionCommand, SessionMutation, StartSessionCommand,
    activate_session, start_session,
};
#[cfg(test)]
pub(crate) use snapshots::{FilePairCommand, read::read_snapshot};
pub(crate) use store_error::StoreError;
pub(crate) use terminal::apply_turn_terminal;
pub(crate) use terminal_reason::recordable as recordable_terminal_reason;
pub(crate) use terminalize::{terminalize_epoch, terminalize_recovery_epoch};
pub(crate) use turn_undo::pending_thread_rewind;
#[cfg(test)]
pub(crate) use {
    activity_ingress::apply_activity_ingress, item_ingress::apply_item_ingress,
    terminal::apply_session_terminal,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrepareTurnCommand {
    pub project_id: SageProjectId,
    pub project_generation: ProjectGeneration,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub runtime_epoch: RuntimeEpoch,
    pub expected_projection_revision: ProjectionRevision,
    pub client_intent_id: ClientIntentId,
    pub prompt: Prompt,
    pub now_millis: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoverRuntimeCommand {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub runtime_epoch: RuntimeEpoch,
    pub terminal_reason: TurnTerminalOutcome,
    pub now_millis: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedTurn {
    pub turn_id: SageTurnId,
    pub item_id: SageItemId,
    pub turn_revision: EntityRevision,
    pub projection_revision: ProjectionRevision,
    pub disposition: MutationDisposition,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationDisposition {
    Applied,
    Duplicate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendObservation {
    ZeroBytes,
    PossibleBytes,
    CompleteBytes,
    Correlated,
    ProcessLost,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnMutationCommand {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub runtime_epoch: RuntimeEpoch,
    pub turn_id: SageTurnId,
    pub expected_revision: EntityRevision,
    pub now_millis: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BeginCancelCommand {
    pub turn: TurnMutationCommand,
    pub client_intent_id: ClientIntentId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnMutation {
    pub state: TurnState,
    pub delivery_state: DeliveryState,
    pub revision: EntityRevision,
    pub projection_revision: ProjectionRevision,
    pub disposition: MutationDisposition,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionTerminalCommand {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub terminal: SessionState,
    pub now_millis: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestStateCommand {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub turn_id: SageTurnId,
    pub runtime_epoch: RuntimeEpoch,
    pub request_id: SageServerRequestId,
    pub state: ServerRequestState,
    /// The non-secret answers kept with an answered question request.
    pub kept_answers: Option<sage_acp_protocol::intent::user_input::UserInputAnswers>,
    pub now_millis: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityMutation {
    pub revision: EntityRevision,
    pub projection_revision: ProjectionRevision,
    pub disposition: MutationDisposition,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FactPayload {
    pub kind: String,
    pub entity_id: String,
    pub state: String,
}

/// A journal sink must commit the entire slice in one database transaction.
/// Implementations may not expose a partial prefix on error.
pub trait AcpStore: Send {
    fn commit(&mut self, batch: &[StoreMutation]) -> Result<StoreCommit, StoreError>;

    /// Commits a bounded group of ready batches, optionally coalescing them
    /// into one database transaction with per-batch savepoint isolation.
    fn commit_group(
        &mut self,
        batches: &[&[StoreMutation]],
    ) -> Vec<Result<StoreCommit, StoreError>> {
        batches.iter().map(|batch| self.commit(batch)).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreCommit {
    pub projection_revision: ProjectionRevision,
    pub results: Vec<StoreMutationResult>,
}

pub(crate) use database_store::DatabaseAcpStore;

fn commit_batch(
    connection: &mut rusqlite::Connection,
    batch: &[StoreMutation],
) -> Result<StoreCommit, StoreError> {
    if batch.is_empty()
        || batch.len()
            > sage_core::limits::LIMITS
                .queues
                .journal_facts_per_transaction as usize
    {
        return Err(StoreError::BatchShape);
    }
    validate_batch_shape(batch)?;
    if batch[0].is_standalone() {
        return mutations::standalone_commit(connection, &batch[0]);
    }
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut results = Vec::with_capacity(batch.len());
    let mut projection_revision = ProjectionRevision::ZERO;
    for mutation in batch {
        let result = match mutation {
            StoreMutation::LookupTurn(command) => {
                let prepared = lookup_prepared_turn(&transaction, command)?;
                projection_revision = prepared
                    .as_ref()
                    .map_or(command.expected_projection_revision, |value| {
                        value.projection_revision
                    });
                StoreMutationResult::Lookup(prepared)
            }
            StoreMutation::LookupActiveTurn(command) => {
                let turn = lookup_active_turn(&transaction, command)?;
                projection_revision = turn
                    .as_ref()
                    .map_or(ProjectionRevision::ZERO, |value| value.projection_revision);
                StoreMutationResult::ActiveTurnLookup(turn)
            }
            StoreMutation::PrepareTurn(command) => {
                let prepared = commands::prepare_turn_in(&transaction, command.clone())?;
                projection_revision = prepared.projection_revision;
                StoreMutationResult::Prepared(prepared)
            }
            StoreMutation::BeginSend(command) => {
                let turn = send::begin_send_in(&transaction, command.clone())?;
                projection_revision = turn.projection_revision;
                StoreMutationResult::Turn(turn)
            }
            StoreMutation::ObserveSend {
                command,
                observation,
                terminal_reason,
            } => {
                let turn = send::record_send_observation_in(
                    &transaction,
                    command.clone(),
                    *observation,
                    terminal_reason.clone(),
                )?;
                projection_revision = turn.projection_revision;
                StoreMutationResult::Turn(turn)
            }
            _ => unreachable!("standalone mutation dispatched before legacy transaction"),
        };
        results.push(result);
    }
    transaction
        .commit()
        .map_err(|_| StoreError::CommitUnknown)?;
    Ok(StoreCommit {
        projection_revision,
        results,
    })
}

fn validate_batch_shape(batch: &[StoreMutation]) -> Result<(), StoreError> {
    if batch.iter().any(StoreMutation::is_standalone) {
        return if batch.len() == 1 {
            Ok(())
        } else {
            Err(StoreError::BatchShape)
        };
    }
    let first = mutation_shape(&batch[0]);
    let contains_lookup = first.2;
    for mutation in &batch[1..] {
        let shape = mutation_shape(mutation);
        if shape.0 != first.0
            || shape.1 != first.1
            || shape.2 != contains_lookup
            || (contains_lookup && !shape.2)
        {
            return Err(StoreError::BatchShape);
        }
    }
    Ok(())
}

fn mutation_shape(mutation: &StoreMutation) -> (&str, &str, bool) {
    match mutation {
        StoreMutation::LookupTurn(command) => {
            (command.project_id.as_str(), command.chat_id.as_str(), true)
        }
        StoreMutation::LookupActiveTurn(command) => {
            (command.project_id.as_str(), command.chat_id.as_str(), true)
        }
        StoreMutation::PrepareTurn(command) => {
            (command.project_id.as_str(), command.chat_id.as_str(), false)
        }
        StoreMutation::BeginSend(command) | StoreMutation::ObserveSend { command, .. } => {
            (command.project_id.as_str(), command.chat_id.as_str(), false)
        }
        _ => unreachable!("standalone mutations are rejected before legacy shape inspection"),
    }
}

#[cfg(test)]
mod activation_resume_tests;
#[cfg(test)]
mod adapter_batch_tests;
#[cfg(test)]
mod extended_tests;
#[cfg(test)]
mod ingress_tests;
#[cfg(test)]
mod journal_store_tests;
#[cfg(test)]
mod pr7_resilience_tests;
#[cfg(test)]
mod pr8_projection_tests;
#[cfg(test)]
mod terminal_reason_tests;
#[cfg(any(test, feature = "test-support"))]
pub mod test_fixtures;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) fn wrap_database(
    path: &std::path::Path,
    connection: rusqlite::Connection,
) -> sage_db::database::Database {
    #[derive(Debug)]
    struct TestAnchor;
    impl sage_db::database::PathAnchor for TestAnchor {
        fn verify_path(&self, _: &std::path::Path) -> sage_core::error::AppResult<()> {
            Ok(())
        }
    }
    sage_db::database::Database::open(
        path,
        connection,
        TestAnchor,
        sage_db::database::DatabaseOptions {
            reader_busy_timeout: std::time::Duration::from_millis(250),
            storage_limits: sage_db::physical_storage::StorageLimits::production(),
        },
    )
    .unwrap()
}

#[cfg(test)]
pub(crate) fn wrap_in_memory(connection: rusqlite::Connection) -> sage_db::database::Database {
    wrap_database(std::path::Path::new(":memory:"), connection)
}
