use sage_acp_protocol::contract::{ProjectionRevision, SafeText};

use crate::acp::{
    ipc::ProjectionChangedV1,
    service::{AcpService, ChatRuntimeRelease, CodexSessionError, explicit_close_deadline},
    store::{
        ReplaceSessionHeadCommand, SessionMutation, StartSessionCommand, replace_session_head,
    },
};

use super::head_continuation::store_error;

impl AcpService {
    /// Atomically replaces any idle head session on the Chat with a new session
    /// for `admitted` (parking and releasing any live runtime lane first).
    pub(crate) async fn switch_session(
        &self,
        admitted: crate::acp::bindings::registry::AdmittedBindingRecord<'_>,
        project_root: &crate::acp::bindings::registry::BindingProjectRoot,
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
        let model_discovery = admitted
            .has_model_discovery()
            .map_err(|error| CodexSessionError::Binding(error.into()))?;
        if model_discovery {
            self.codex_discovery
                .validate_session_model(
                    project_root
                        .codex_project_root()
                        .map_err(|_| CodexSessionError::Intent)?,
                    &command.binding_id,
                    identity.binding_digest,
                    command.model_id.as_ref(),
                )
                .map_err(|_| CodexSessionError::Intent)?;
        } else if command
            .model_id
            .as_ref()
            .is_some_and(|model| !admitted.accepts_launch_model(model.as_str()))
        {
            return Err(CodexSessionError::Intent);
        }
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

        // Parking the previous live lane may have advanced `projection_revision`;
        // the caller's original revision was already verified before parking.
        let current_rev: i64 = self
            .database
            .connection()
            .query_row(
                "SELECT projection_revision FROM chats WHERE project_id=?1 AND id=?2",
                rusqlite::params![command.project_id.as_str(), command.chat_id.as_str()],
                |row| row.get(0),
            )
            .map_err(|_| CodexSessionError::Intent)?;
        if let Ok(rev) = ProjectionRevision::new(current_rev.max(0) as u64)
            && rev.get() > command.expected_projection_revision.get()
        {
            command.expected_projection_revision = rev;
        }

        let project_id = command.project_id.clone();
        let chat_id = command.chat_id.clone();
        let mut connection = self
            .database
            .write_connection()
            .map_err(|_| CodexSessionError::Intent)?;
        let mutation = replace_session_head(
            &mut connection,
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
