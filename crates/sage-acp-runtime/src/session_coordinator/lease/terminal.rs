use super::*;
use sage_acp_protocol::contract::RequiredText;

impl SessionTreeLease {
    pub async fn close_session(
        &mut self,
        command: CloseSessionCommand,
    ) -> Result<SessionMutation, SessionCoordinatorError> {
        self.validate(
            &command.project_id,
            &command.chat_id,
            &command.session_id,
            command.runtime_epoch,
        )?;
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
        self.coordinator
            .publish(&self.owner.project_id, &self.owner.chat_id, &mutation)?;
        Ok(mutation)
    }

    #[cfg(test)]
    pub async fn finalize_close_after_zero_process(
        &mut self,
        command: FinalizeCloseCommand,
        proof: ZeroProcessProof,
    ) -> Result<SessionMutation, SessionCoordinatorError> {
        self.finalize_close_after_zero_process_retained(command, proof)
            .await
            .map_err(|(error, _proof)| error)
    }

    pub(crate) async fn finalize_close_after_zero_process_retained(
        &mut self,
        command: FinalizeCloseCommand,
        proof: ZeroProcessProof,
    ) -> Result<SessionMutation, (SessionCoordinatorError, ZeroProcessProof)> {
        let request = &command.request;
        if let Err(error) = self.validate_zero(
            &proof,
            &request.project_id,
            &request.chat_id,
            &request.session_id,
            request.runtime_epoch,
        ) {
            return Err((error, proof));
        }
        self.commit_terminal_retained(StoreMutation::FinalizeClose(command), proof)
            .await
    }

    /// Puts the session aside for reuse once its host has shut down.
    pub(crate) async fn park_after_shutdown(
        &mut self,
        proof: ZeroProcessProof,
    ) -> Result<SessionMutation, (SessionCoordinatorError, ZeroProcessProof)> {
        if let Err(error) = self.validate_proof(&proof) {
            return Err((error, proof));
        }
        let Ok(exit_kind) = RequiredText::new("exitKind", "hostShutdown") else {
            return Err((SessionCoordinatorError::Intent, proof));
        };
        let command = ParkSessionCommand {
            project_id: self.owner.project_id.clone(),
            chat_id: self.owner.chat_id.clone(),
            session_id: self.owner.session_id.clone(),
            runtime_epoch: self.owner.runtime_epoch,
            exit_kind,
            now_millis: sage_core::time::now_millis(),
        };
        self.commit_terminal_retained(StoreMutation::ParkSession(command), proof)
            .await
    }

    #[cfg(test)]
    pub(super) async fn commit_terminal(
        &mut self,
        mutation: StoreMutation,
        proof: ZeroProcessProof,
    ) -> Result<SessionMutation, SessionCoordinatorError> {
        let committed = self
            .coordinator
            .commit(JournalLane::Control, mutation)
            .await?;
        validate_mutation(&self.owner, &committed)?;
        let publication =
            self.coordinator
                .publish(&self.owner.project_id, &self.owner.chat_id, &committed);
        self.converge(proof)?;
        publication?;
        Ok(committed)
    }

    pub(super) async fn commit_terminal_retained(
        &mut self,
        mutation: StoreMutation,
        proof: ZeroProcessProof,
    ) -> Result<SessionMutation, (SessionCoordinatorError, ZeroProcessProof)> {
        let committed = self
            .coordinator
            .commit(JournalLane::Control, mutation)
            .await;
        self.converge_committed(committed)
            .map_err(|error| (error, proof))
    }

    pub(super) fn converge_committed(
        &mut self,
        committed: Result<SessionMutation, SessionCoordinatorError>,
    ) -> Result<SessionMutation, SessionCoordinatorError> {
        let committed = committed?;
        validate_mutation(&self.owner, &committed)?;
        self.coordinator
            .publish(&self.owner.project_id, &self.owner.chat_id, &committed)?;
        let tree = self.tree.take().ok_or(SessionCoordinatorError::Converged)?;
        tree.zero_process_converged_retained()
            .map_err(|(tree, error)| {
                self.tree = Some(tree);
                SessionCoordinatorError::from(error)
            })?;
        Ok(committed)
    }
}
