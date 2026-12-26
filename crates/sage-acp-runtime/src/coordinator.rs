use std::sync::Arc;

use sage_acp_core::{IntentSnapshot, ProjectionChangedV1, validate_base_intent};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::ProjectionRevision,
    lifecycle::{DeliveryState, TurnState},
    scheduler::{RunningTurnLease, RuntimeOwner, SchedulerError, TreeLease, TurnReservation},
};
use sage_acp_store::{
    MutationDisposition, PrepareTurnCommand, PreparedTurn, SendObservation, StoreCommit,
    StoreMutation, StoreMutationResult, TurnMutation, TurnMutationCommand,
};

mod harness;
mod prepare;
mod turn_control;

pub use prepare::{AmbiguousTurnReservation, PrepareFailure, PrepareRecovery};
use prepare::{one_prepared, prepare_failure};

use super::{
    journal::{JournalError, JournalHandle, JournalLane},
    projection_publisher::{
        ProjectionPublishError, ProjectionPublishStatus, ProjectionPublisher, TurnNotice,
    },
};

pub trait ProjectIntentAuthority: Send + Sync {
    fn current_snapshot(&self, command: &PrepareTurnCommand) -> Option<IntentSnapshot>;
    fn harness_turn_mode(&self, _owner: &RuntimeOwner) -> Option<&'static str> {
        None
    }
    fn access_chosen_since_message(&self, _owner: &RuntimeOwner) -> bool {
        true
    }
    fn harness_turn_access(&self, _owner: &RuntimeOwner) -> Option<SessionAccessMode> {
        None
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CoordinatorError {
    #[error("the project/session intent is stale or foreign")]
    Intent,
    #[error(transparent)]
    Scheduler(#[from] SchedulerError),
    #[error(transparent)]
    Journal(#[from] JournalError),
    #[error(transparent)]
    Projection(#[from] ProjectionPublishError),
    #[error("journal returned an unexpected mutation result")]
    JournalProtocol,
    #[error("zero-byte prompt retry is exhausted")]
    RetryExhausted,
    #[error("projection mailbox changed owner; authoritative bootstrap is required")]
    BootstrapRequired,
    #[error("durable adapter Turn cursor belongs to a foreign Turn")]
    AdapterCursorForeign,
    #[error("durable adapter Turn cursor is stale or conflicts with the accepted cursor")]
    AdapterCursorStale,
}

pub struct SendCoordinator<A> {
    authority: Arc<A>,
    journal: JournalHandle,
    publisher: Arc<dyn ProjectionPublisher>,
}

pub enum PrepareDispatch {
    Applied(Box<ActiveDispatch>),
    Duplicate,
}

struct AcceptedTurn {
    state: TurnState,
    delivery: DeliveryState,
    projection_revision: ProjectionRevision,
}

pub struct ActiveDispatch {
    journal: JournalHandle,
    publisher: Arc<dyn ProjectionPublisher>,
    lease: Option<RunningTurnLease>,
    command: TurnMutationCommand,
    accepted: AcceptedTurn,
    projection_retry_pending: bool,
    attempts: u8,
    commit_unknown_reconciliations: u8,
}

impl<A: ProjectIntentAuthority> SendCoordinator<A> {
    pub fn new(
        authority: Arc<A>,
        journal: JournalHandle,
        publisher: Arc<dyn ProjectionPublisher>,
    ) -> Self {
        Self {
            authority,
            journal,
            publisher,
        }
    }

    pub async fn prepare(
        &self,
        tree: &TreeLease,
        command: PrepareTurnCommand,
    ) -> Result<PrepareDispatch, Box<PrepareFailure>> {
        let snapshot = self
            .authority
            .current_snapshot(&command)
            .ok_or_else(|| prepare_failure(CoordinatorError::Intent))?;
        validate_base_intent(
            &command.owner.project_id,
            command.project_generation,
            &command.owner.chat_id,
            command.expected_projection_revision,
            &snapshot,
        )
        .map_err(|_| prepare_failure(CoordinatorError::Intent))?;
        if snapshot.session_id.as_ref() != Some(&command.owner.session_id)
            || snapshot.runtime_epoch != Some(command.owner.runtime_epoch)
        {
            return Err(prepare_failure(CoordinatorError::Intent));
        }

        if self.is_prepared(&command).await? {
            return Ok(PrepareDispatch::Duplicate);
        }
        if snapshot.turn_id.is_some() {
            return Err(prepare_failure(SchedulerError::TurnCapacity.into()));
        }

        if tree.owner() != &command.owner {
            return Err(prepare_failure(CoordinatorError::Intent));
        }
        let reservation = match tree.reserve_turn() {
            Ok(reservation) => reservation,
            Err(SchedulerError::TurnCapacity) if self.is_prepared(&command).await? => {
                return Ok(PrepareDispatch::Duplicate);
            }
            Err(error) => return Err(prepare_failure(error.into())),
        };
        let mutation = StoreMutation::PrepareTurn(command.clone());
        let (reservation, prepared) = self
            .open_reserved(reservation, &mutation, command.now_millis, one_prepared)
            .await?;
        if prepared.disposition == MutationDisposition::Duplicate {
            reservation
                .abort_before_durable_commit()
                .map_err(|error| prepare_failure(error.into()))?;
            publish(
                self.publisher.as_ref(),
                &command.owner,
                prepared.projection_revision,
                TurnNotice::None,
            )
            .map_err(prepare_failure)?;
            return Ok(PrepareDispatch::Duplicate);
        }
        let turn = TurnMutationCommand {
            owner: command.owner,
            turn_id: prepared.turn_id,
            expected_revision: prepared.turn_revision,
            now_millis: command.now_millis,
        };
        let accepted = AcceptedTurn {
            state: TurnState::Queued,
            delivery: DeliveryState::NotWritten,
            projection_revision: prepared.projection_revision,
        };
        self.activate(reservation, mutation, turn, accepted)
            .map(|active| PrepareDispatch::Applied(Box::new(active)))
    }

    async fn is_prepared(&self, command: &PrepareTurnCommand) -> Result<bool, Box<PrepareFailure>> {
        let mutation = StoreMutation::LookupTurn(command.clone());
        let commit = commit(
            &self.journal,
            JournalLane::Data,
            mutation,
            command.now_millis,
        )
        .await
        .map_err(|error| prepare_failure(error.into()))?;
        match commit.results.as_slice() {
            [StoreMutationResult::Lookup(prepared)]
                if prepared.as_ref().is_none_or(|value| {
                    value.projection_revision == commit.projection_revision
                }) =>
            {
                Ok(prepared.is_some())
            }
            _ => Err(prepare_failure(CoordinatorError::JournalProtocol)),
        }
    }
}

async fn commit(
    journal: &JournalHandle,
    lane: JournalLane,
    mutation: StoreMutation,
    now_millis: i64,
) -> Result<StoreCommit, JournalError> {
    let patience = match lane {
        JournalLane::Data => 30_000,
        JournalLane::Control => 5_000,
    };
    let deadline = u64::try_from(now_millis)
        .unwrap_or_default()
        .saturating_add(patience);
    journal
        .enqueue_one(lane, mutation, deadline)?
        .committed()
        .await
}

fn publish(
    publisher: &dyn ProjectionPublisher,
    owner: &RuntimeOwner,
    projection_revision: ProjectionRevision,
    notice: TurnNotice,
) -> Result<(), CoordinatorError> {
    let event = ProjectionChangedV1::for_owner(owner, projection_revision);
    match publisher.publish_committed_with(event, notice)? {
        ProjectionPublishStatus::BootstrapRequired | ProjectionPublishStatus::RecoveryRequired => {
            Err(CoordinatorError::BootstrapRequired)
        }
        ProjectionPublishStatus::Published | ProjectionPublishStatus::Coalesced => Ok(()),
    }
}
