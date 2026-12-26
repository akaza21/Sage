use super::*;
use sage_acp_protocol::contract::RequiredText;

impl SessionTreeLease {
    pub async fn close_session(
        &mut self,
        command: CloseSessionCommand,
    ) -> Result<SessionMutation, SessionCoordinatorError> {
        self.validate(&command.owner)?;
        let mutation = self
            .coordinator
            .commit(JournalLane::Control, StoreMutation::CloseSession(command))
            .await?;
        validate_mutation(&self.owner, &mutation)?;
        if mutation.disposition == sage_acp_store::MutationDisposition::Applied {
            self.tree
                .as_ref()
                .ok_or(SessionCoordinatorError::Converged)?
                .begin_draining()?;
        }
        self.coordinator.publish_for(&self.owner, &mutation)?;
        Ok(mutation)
    }

    pub(crate) async fn finalize_close_after_zero_process(
        &mut self,
        command: FinalizeCloseCommand,
        proof: &ZeroProcessProof,
    ) -> Result<SessionMutation, SessionCoordinatorError> {
        self.validate(&command.request.owner)?;
        self.commit_terminal(StoreMutation::FinalizeClose(command), proof)
            .await
    }

    /// Puts the session aside for reuse once its host has shut down.
    pub(crate) async fn park_after_shutdown(
        &mut self,
        proof: &ZeroProcessProof,
    ) -> Result<SessionMutation, SessionCoordinatorError> {
        let park = StoreMutation::ParkSession(ParkSessionCommand {
            owner: self.owner.clone(),
            exit_kind: RequiredText::new("exitKind", "hostShutdown")
                .map_err(|_| SessionCoordinatorError::Intent)?,
            now_millis: sage_core::time::now_millis(),
        });
        self.commit_terminal(park, proof).await
    }

    pub(super) async fn commit_terminal(
        &mut self,
        mutation: StoreMutation,
        proof: &ZeroProcessProof,
    ) -> Result<SessionMutation, SessionCoordinatorError> {
        self.validate_proof(proof)?;
        let committed = self
            .coordinator
            .commit(JournalLane::Control, mutation)
            .await?;
        self.converge_committed(committed)
    }

    pub(super) fn converge_committed(
        &mut self,
        committed: SessionMutation,
    ) -> Result<SessionMutation, SessionCoordinatorError> {
        validate_mutation(&self.owner, &committed)?;
        self.coordinator.publish_for(&self.owner, &committed)?;
        let tree = self.tree.take().ok_or(SessionCoordinatorError::Converged)?;
        tree.zero_process_converged_retained()
            .map_err(|(tree, error)| {
                self.tree = Some(tree);
                SessionCoordinatorError::from(error)
            })?;
        Ok(committed)
    }
}
