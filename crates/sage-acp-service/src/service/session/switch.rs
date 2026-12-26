use sage_acp_core::ProjectionChangedV1;

use crate::service::{
    AcpService, CodexSessionError, explicit_close_deadline,
    registry::{AdmittedBindingRecord, BindingProjectRoot},
};
use sage_acp_store::{
    ReplaceSessionHeadCommand, SessionMutation, StartSessionCommand, replace_session_head,
};

use super::head_continuation::store_error;

impl AcpService {
    pub async fn switch_session(
        &self,
        admitted: AdmittedBindingRecord<'_>,
        project_root: &BindingProjectRoot,
        mut command: StartSessionCommand,
        carry_context: bool,
    ) -> Result<SessionMutation, CodexSessionError> {
        self.admit_session_start(&admitted, project_root, &mut command)?;

        if let Err(release) = self.release_chat_runtime(
            &command.project_id,
            &command.chat_id,
            explicit_close_deadline(),
            || true,
        ) {
            return Err(super::release_refusal(
                release,
                "Stop the running turn before switching harnesses.",
            ));
        }

        let current = self
            .projection_revision(&command.project_id, &command.chat_id)
            .map_err(|_| CodexSessionError::Intent)?;
        if current.get() > command.expected_projection_revision.get() {
            command.expected_projection_revision = current;
        }

        let project_id = command.project_id.clone();
        let chat_id = command.chat_id.clone();
        let mutation = replace_session_head(
            &self.database,
            ReplaceSessionHeadCommand {
                start: command,
                carry_context,
            },
        )
        .map_err(store_error)?;
        let _ = self.publisher.publish_committed(ProjectionChangedV1 {
            project_id,
            chat_id,
            session_id: mutation.session_id.clone(),
            projection_revision: mutation.projection_revision,
            child_projection_epoch: 0,
        });
        Ok(mutation)
    }
}
