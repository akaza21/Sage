use sage_acp_core::ProjectionChangedV1;
use sage_acp_protocol::contract::{ProjectionRevision, SafeText};

use crate::service::{AcpService, ChatRuntimeRelease, CodexSessionError, explicit_close_deadline};
use sage_acp_store::{
    ReplaceSessionHeadCommand, SessionMutation, StartSessionCommand, replace_session_head,
};

use super::head_continuation::store_error;

impl AcpService {
    pub async fn switch_session(
        &self,
        admitted: crate::service::registry::AdmittedBindingRecord<'_>,
        project_root: &crate::service::registry::BindingProjectRoot,
        mut command: StartSessionCommand,
        carry_context: bool,
    ) -> Result<SessionMutation, CodexSessionError> {
        let identity = admitted.identity();
        if command.binding_id.as_str() != admitted.binding_id() {
            return Err(CodexSessionError::Intent);
        }
        project_root
            .revalidate()
            .map_err(|_| CodexSessionError::Intent)?;
        self.admit_session_model(&admitted, project_root, &command)?;
        command.binding_digest = identity.binding_digest_hex.to_owned();
        command.harness_version = (!identity.harness_version.is_empty())
            .then(|| SafeText::new("harnessVersion", identity.harness_version))
            .transpose()
            .map_err(|_| CodexSessionError::Intent)?;

        if let Err(release) = self.release_chat_runtime(
            &command.project_id,
            &command.chat_id,
            explicit_close_deadline(),
            || true,
        ) {
            return Err(match release {
                ChatRuntimeRelease::TurnRunning => CodexSessionError::PromptRefused(
                    "Stop the running turn before switching harnesses.",
                ),
                ChatRuntimeRelease::LaneBusy
                | ChatRuntimeRelease::ControlRunning
                | ChatRuntimeRelease::Unsettled => CodexSessionError::Recovery,
            });
        }

        let current_rev = sage_acp_store::chat_projection_revision(
            &self.database,
            command.project_id.as_str(),
            command.chat_id.as_str(),
        )
        .map_err(|_| CodexSessionError::Intent)?
        .ok_or(CodexSessionError::Intent)?;
        if let Ok(rev) = ProjectionRevision::new(current_rev.max(0) as u64)
            && rev.get() > command.expected_projection_revision.get()
        {
            command.expected_projection_revision = rev;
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
