use super::*;
use crate::journal::JournalTicket;
use sage_acp_protocol::scheduler::RuntimeOwner;

impl SessionCoordinator {
    pub fn new(
        journal: JournalHandle,
        scheduler: Scheduler,
        publisher: Arc<dyn ProjectionPublisher>,
    ) -> Self {
        Self {
            journal,
            scheduler,
            publisher,
        }
    }

    pub async fn start_session(
        &self,
        command: StartSessionCommand,
    ) -> Result<SessionMutation, SessionCoordinatorError> {
        let (project_id, chat_id) = (command.project_id.clone(), command.chat_id.clone());
        let mutation = self
            .commit(JournalLane::Data, StoreMutation::StartSession(command))
            .await?;
        self.publish(
            ProjectionChangedV1 {
                project_id,
                chat_id,
                session_id: mutation.session_id.clone(),
                projection_revision: mutation.projection_revision,
                child_projection_epoch: 0,
            },
            TurnNotice::None,
        )?;
        Ok(mutation)
    }

    pub fn recover_runtime_after_zero_process(
        &self,
        owner: &RuntimeOwner,
        proof: &ZeroProcessProof,
        terminal_reason: TurnTerminalOutcome,
    ) -> Result<(), SessionCoordinatorError> {
        if proof.owner != *owner {
            return Err(SessionCoordinatorError::Intent);
        }
        let recover = StoreMutation::RecoverRuntimeAfterZero(RecoverRuntimeCommand {
            owner: owner.clone(),
            terminal_reason,
            now_millis: sage_core::time::now_millis(),
        });
        let commit = self
            .enqueue(JournalLane::Control, recover)?
            .blocking_committed()?;
        let revision = commit.projection_revision;
        match commit.results.as_slice() {
            [StoreMutationResult::Recovery(report)]
                if report.recovered_sessions <= 1
                    && report.projection_revision == Some(revision) => {}
            _ => return Err(SessionCoordinatorError::JournalProtocol),
        }
        self.publish(
            ProjectionChangedV1::for_owner(owner, revision),
            TurnNotice::Possible,
        )?;
        self.scheduler.recover_owner_after_zero_process(owner)?;
        Ok(())
    }

    pub async fn activate_session(
        &self,
        command: ActivateSessionCommand,
    ) -> Result<SessionTreeLease, Box<ActivationFailure>> {
        let failed = |error| {
            Box::new(ActivationFailure {
                error,
                recovery: None,
            })
        };
        let tree = self
            .scheduler
            .reserve_tree(command.owner.clone())
            .map_err(|error| failed(error.into()))?;
        let activation = ActivationRecovery {
            coordinator: self.clone(),
            command,
            tree,
            committed: None,
        };
        activation.retry().await.map_err(|failure| match *failure {
            ActivationFailure {
                error: SessionCoordinatorError::Journal(error),
                recovery: Some(unsaved),
            } if !commit_unknown(&error) => {
                let released = unsaved.tree.zero_process_converged();
                failed(released.map_or_else(Into::into, |()| error.into()))
            }
            failure => Box::new(failure),
        })
    }

    fn enqueue(
        &self,
        lane: JournalLane,
        mutation: StoreMutation,
    ) -> Result<JournalTicket, JournalError> {
        self.journal.enqueue_one(lane, mutation, deadline(lane))
    }

    pub(super) async fn commit(
        &self,
        lane: JournalLane,
        mutation: StoreMutation,
    ) -> Result<SessionMutation, SessionCoordinatorError> {
        one_session(self.enqueue(lane, mutation)?.committed().await?)
    }

    pub(super) fn commit_blocking(
        &self,
        lane: JournalLane,
        mutation: StoreMutation,
    ) -> Result<SessionMutation, SessionCoordinatorError> {
        one_session(self.enqueue(lane, mutation)?.blocking_committed()?)
    }

    pub(super) fn publish_for(
        &self,
        owner: &RuntimeOwner,
        mutation: &SessionMutation,
    ) -> Result<(), SessionCoordinatorError> {
        self.publish(
            ProjectionChangedV1::for_owner(owner, mutation.projection_revision),
            TurnNotice::None,
        )
    }

    fn publish(
        &self,
        event: ProjectionChangedV1,
        turn_notice: TurnNotice,
    ) -> Result<(), SessionCoordinatorError> {
        match self.publisher.publish_committed_with(event, turn_notice)? {
            ProjectionPublishStatus::BootstrapRequired
            | ProjectionPublishStatus::RecoveryRequired => {
                Err(SessionCoordinatorError::BootstrapRequired)
            }
            _ => Ok(()),
        }
    }
}
