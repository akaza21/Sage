use super::*;
use crate::{CoordinatorError, PrepareFailure};

mod terminal;

impl ZeroProcessProof {
    pub fn from_supervisor(
        owner: RuntimeOwner,
        token: &ZeroProcessToken,
    ) -> Result<Self, SessionCoordinatorError> {
        if owner.runtime_epoch.get() != token.runtime_epoch() {
            return Err(SessionCoordinatorError::Intent);
        }
        Ok(Self { owner })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn confirmed(owner: RuntimeOwner) -> Self {
        Self { owner }
    }
}

impl SessionTreeLease {
    pub fn owner(&self) -> &RuntimeOwner {
        &self.owner
    }

    pub async fn prepare_turn<A: ProjectIntentAuthority>(
        &self,
        coordinator: &SendCoordinator<A>,
        command: sage_acp_store::PrepareTurnCommand,
    ) -> Result<PrepareDispatch, Box<PrepareFailure>> {
        match &self.tree {
            Some(tree) if command.owner == self.owner => coordinator.prepare(tree, command).await,
            _ => Err(unprepared(CoordinatorError::Intent)),
        }
    }

    pub async fn open_harness_turn<A: ProjectIntentAuthority>(
        &self,
        coordinator: &SendCoordinator<A>,
        mode: Option<sage_acp_core::HarnessTurnAuthority>,
        now_millis: i64,
    ) -> Result<crate::ActiveDispatch, Box<PrepareFailure>> {
        let Some(tree) = &self.tree else {
            return Err(unprepared(SchedulerError::StaleToken.into()));
        };
        coordinator.open_harness_turn(tree, mode, now_millis).await
    }

    pub async fn complete_activation(
        &mut self,
        command: CompleteActivationCommand,
    ) -> Result<SessionMutation, SessionCoordinatorError> {
        self.validate(&command.owner)?;
        let mutation = self
            .coordinator
            .commit(
                JournalLane::Data,
                StoreMutation::CompleteActivation(command),
            )
            .await?;
        validate_mutation(&self.owner, &mutation)?;
        self.coordinator.publish_for(&self.owner, &mutation)?;
        Ok(mutation)
    }

    pub async fn abort_activation_after_zero_process(
        &mut self,
        command: sage_acp_store::AbortActivationCommand,
        proof: &ZeroProcessProof,
    ) -> Result<SessionMutation, SessionCoordinatorError> {
        self.validate(&command.owner)?;
        self.commit_terminal(StoreMutation::AbortActivation(command), proof)
            .await
    }

    pub fn abort_activation_after_zero_process_blocking(
        &mut self,
        command: sage_acp_store::AbortActivationCommand,
        proof: &ZeroProcessProof,
    ) -> Result<SessionMutation, SessionCoordinatorError> {
        self.validate(&command.owner)?;
        self.validate_proof(proof)?;
        let committed = self.coordinator.commit_blocking(
            JournalLane::Control,
            StoreMutation::AbortActivation(command),
        )?;
        self.converge_committed(committed)
    }

    pub(super) fn validate_proof(
        &self,
        proof: &ZeroProcessProof,
    ) -> Result<(), SessionCoordinatorError> {
        if proof.owner != self.owner {
            return Err(SessionCoordinatorError::Intent);
        }
        Ok(())
    }

    pub(super) fn validate(&self, owner: &RuntimeOwner) -> Result<(), SessionCoordinatorError> {
        if self.tree.is_none() || owner != &self.owner {
            return Err(SessionCoordinatorError::Intent);
        }
        Ok(())
    }
}

fn unprepared(error: CoordinatorError) -> Box<PrepareFailure> {
    Box::new(PrepareFailure {
        error,
        recovery: None,
    })
}
