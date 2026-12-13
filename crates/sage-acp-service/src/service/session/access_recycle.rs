use sage_acp_core::PromptSendError;
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{
        ClientIntentId, ProjectGeneration, ProjectionRevision, SageChatId, SageProjectId,
        SageRootId,
    },
    intent::BindingId,
};
use sage_acp_runtime::HostPromptIntent;
use sage_acp_store::ActivateSessionCommand;
use sage_db::database::Database;
use sage_project::{ProjectRootAcquisitionError, ProjectRootAuthority};
use sage_workbench_store::ProjectRegistryStore;

use crate::service::{
    AcpService, ChatRuntimeRelease, CodexSessionError, SessionDispatchError,
    explicit_close_deadline, project_roots::ProjectRoots,
};

struct DatabaseProjectRoots<'a> {
    project_id: &'a SageProjectId,
    generation: ProjectGeneration,
}

impl ProjectRoots for DatabaseProjectRoots<'_> {
    fn project_id(&self) -> &SageProjectId {
        self.project_id
    }

    fn root_authority(
        &self,
        database: &Database,
        root_id: &SageRootId,
    ) -> Result<ProjectRootAuthority, ProjectRootAcquisitionError> {
        database.project_root_authority_for(self.project_id, self.generation, root_id)
    }
}

impl AcpService {
    pub(crate) fn recycle_for_access_mode_if_needed(
        &self,
        binding_id: &BindingId,
        mut intent: HostPromptIntent,
    ) -> Result<HostPromptIntent, PromptSendError<SessionDispatchError>> {
        let admitted = self
            .resolve_session_binding(binding_id)
            .map_err(|_| PromptSendError::not_started(SessionDispatchError::Binding))?;
        if !admitted.has_full_access_launch_arg() {
            return Ok(intent);
        }
        let want_full_access = intent.access_mode == SessionAccessMode::FullAccess;
        let owner = intent.owner();
        let Some(lane) = self.lane_for(&owner) else {
            return Ok(intent);
        };
        if lane.runtime.launched_full_access() == want_full_access {
            return Ok(intent);
        }
        tracing::info!(
            session_id = owner.session_id.as_str(),
            from_full_access = !want_full_access,
            to_full_access = want_full_access,
            "recycling live ACP runtime for access mode launch-flag transition"
        );
        if let Err(release) = sage_core::blocking::in_place(|| {
            self.release_chat_runtime(
                &owner.project_id,
                &owner.chat_id,
                explicit_close_deadline(),
                || true,
            )
        }) {
            let error = match release {
                ChatRuntimeRelease::TurnRunning => CodexSessionError::PromptRefused(
                    "Stop the running turn before changing access mode.",
                ),
                ChatRuntimeRelease::LaneBusy
                | ChatRuntimeRelease::ControlRunning
                | ChatRuntimeRelease::Unsettled => CodexSessionError::Recovery,
            };
            return Err(PromptSendError::not_started(
                SessionDispatchError::Operation(error),
            ));
        }
        let roots = DatabaseProjectRoots {
            project_id: &owner.project_id,
            generation: intent.command.project_generation,
        };
        let project_root = admitted.project_root(&self.database, &roots).map_err(|_| {
            PromptSendError::not_started(SessionDispatchError::Operation(CodexSessionError::Intent))
        })?;
        let pre_rev = fresh_projection_revision(&self.database, &owner.project_id, &owner.chat_id)?;
        let next_epoch = super::next_runtime_epoch(&self.database, &owner.session_id)
            .map_err(|err| PromptSendError::not_started(SessionDispatchError::Operation(err)))?;
        let artifact_digest = admitted.identity().artifact_digest.to_owned();
        let activate = ActivateSessionCommand {
            project_id: owner.project_id.clone(),
            chat_id: owner.chat_id.clone(),
            expected_projection_revision: pre_rev,
            client_intent_id: ClientIntentId::new(),
            session_id: owner.session_id.clone(),
            runtime_epoch: next_epoch,
            artifact_digest,
            now_millis: sage_core::time::now_millis(),
        };
        let activated = run_async_in_place(self.activate_head_session_with_full_access(
            admitted,
            activate,
            project_root,
            Some(want_full_access),
        ))
        .map_err(|err| PromptSendError::not_started(SessionDispatchError::Operation(err)))?;
        let post_rev =
            fresh_projection_revision(&self.database, &activated.project_id, &activated.chat_id)?;
        intent.command.session_id = activated.session_id;
        intent.command.runtime_epoch = activated.runtime_epoch;
        intent.command.expected_projection_revision = post_rev;
        Ok(intent)
    }
}

fn fresh_projection_revision(
    database: &Database,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
) -> Result<ProjectionRevision, PromptSendError<SessionDispatchError>> {
    let raw =
        sage_acp_store::chat_projection_revision(database, project_id.as_str(), chat_id.as_str())
            .map_err(|_| {
                PromptSendError::not_started(SessionDispatchError::Operation(
                    CodexSessionError::Recovery,
                ))
            })?
            .ok_or_else(|| {
                PromptSendError::not_started(SessionDispatchError::Operation(
                    CodexSessionError::Intent,
                ))
            })?;
    ProjectionRevision::new(raw.max(0) as u64).map_err(|_| {
        PromptSendError::not_started(SessionDispatchError::Operation(CodexSessionError::Intent))
    })
}

fn run_async_in_place<F>(future: F) -> F::Output
where
    F: std::future::Future + Send,
    F::Output: Send,
{
    match tokio::runtime::Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(|| handle.block_on(future))
        }
        Ok(_) => std::thread::scope(|scope| {
            scope
                .spawn(|| sage_core::rt::block_on(future))
                .join()
                .expect("access mode recycle worker panicked")
        }),
        Err(_) => sage_core::rt::block_on(future),
    }
}
