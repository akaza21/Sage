use sage_acp_core::PromptSendError;
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{
        ClientIntentId, ProjectGeneration, ProjectionRevision, SageChatId, SageProjectId,
        SageRootId,
    },
    intent::{BindingId, ModelId},
    scheduler::RuntimeOwner,
};
use sage_acp_runtime::HostPromptIntent;
use sage_acp_store::{ActivateSessionCommand, CloseSessionCommand, StartSessionCommand};
use sage_db::database::Database;
use sage_project::{ProjectRootAcquisitionError, ProjectRootAuthority};
use sage_workbench_store::ProjectRegistryStore;

use crate::service::{
    AcpService, ChatRuntimeRelease, CodexSessionError, SessionDispatchError,
    explicit_close_deadline, project_roots::ProjectRoots, registry::BindingProjectRoot,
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
    /// Ensures a live runtime lane matches `access_mode`'s required launch-time full-access flag,
    /// recycling the runtime (parking a multi-turn session to resume, or cleanly replacing a 0-turn
    /// idle session) when the launch flag must flip.
    pub async fn ensure_access_mode_runtime(
        &self,
        binding_id: &BindingId,
        owner: RuntimeOwner,
        project_generation: ProjectGeneration,
        access_mode: SessionAccessMode,
        project_root: Option<BindingProjectRoot>,
    ) -> Result<RuntimeOwner, SessionDispatchError> {
        let admitted = self
            .resolve_session_binding(binding_id)
            .map_err(|_| SessionDispatchError::Binding)?;
        if !admitted.has_full_access_launch_arg() {
            return Ok(owner);
        }
        let want_full_access = access_mode == SessionAccessMode::FullAccess;
        {
            let Some(lane) = self.lane_for(&owner) else {
                return Ok(owner);
            };
            if lane.runtime.launched_full_access() == want_full_access {
                return Ok(owner);
            }
            if lane
                .scheduler
                .active()
                .is_some_and(|active| active.tree == owner && active.turn_reserved)
            {
                return Err(SessionDispatchError::Operation(
                    CodexSessionError::PromptRefused(
                        "Stop the running turn before changing access mode.",
                    ),
                ));
            }
        }
        let has_completed_turn = sage_acp_store::session_runtime_has_completed_turn(
            &self.database,
            owner.session_id.as_str(),
            owner.runtime_epoch.get() as i64,
        )
        .unwrap_or(false);
        tracing::info!(
            session_id = owner.session_id.as_str(),
            from_full_access = !want_full_access,
            to_full_access = want_full_access,
            has_completed_turn,
            "recycling live ACP runtime for access mode launch-flag transition"
        );
        if has_completed_turn {
            self.recycle_resumable_session(
                binding_id,
                owner,
                project_generation,
                want_full_access,
                project_root,
            )
            .await
        } else {
            self.recycle_idle_zero_turn_session(
                binding_id,
                owner,
                project_generation,
                want_full_access,
                project_root,
            )
            .await
        }
    }

    async fn recycle_resumable_session(
        &self,
        binding_id: &BindingId,
        owner: RuntimeOwner,
        project_generation: ProjectGeneration,
        want_full_access: bool,
        project_root: Option<BindingProjectRoot>,
    ) -> Result<RuntimeOwner, SessionDispatchError> {
        if let Err(release) = self
            .release_chat_runtime_until(
                &owner.project_id,
                &owner.chat_id,
                explicit_close_deadline(),
                || true,
            )
            .await
        {
            let error = match release {
                ChatRuntimeRelease::TurnRunning => CodexSessionError::PromptRefused(
                    "Stop the running turn before changing access mode.",
                ),
                ChatRuntimeRelease::LaneBusy
                | ChatRuntimeRelease::ControlRunning
                | ChatRuntimeRelease::Unsettled => CodexSessionError::Recovery,
            };
            return Err(SessionDispatchError::Operation(error));
        }
        let admitted = self
            .resolve_session_binding(binding_id)
            .map_err(|_| SessionDispatchError::Binding)?;
        let project_root = match project_root {
            Some(root) => root,
            None => resolve_project_root(
                &self.database,
                &admitted,
                &owner.project_id,
                project_generation,
            )?,
        };
        let pre_rev = fresh_projection_revision(&self.database, &owner.project_id, &owner.chat_id)?;
        let next_epoch = super::next_runtime_epoch(&self.database, &owner.session_id)
            .map_err(SessionDispatchError::Operation)?;
        let artifact_digest = admitted.identity().artifact_digest.to_owned();
        let activate = ActivateSessionCommand {
            project_id: owner.project_id,
            chat_id: owner.chat_id,
            expected_projection_revision: pre_rev,
            client_intent_id: ClientIntentId::new(),
            session_id: owner.session_id,
            runtime_epoch: next_epoch,
            artifact_digest,
            now_millis: sage_core::time::now_millis(),
        };
        self.activate_head_session_with_full_access(
            admitted,
            activate,
            project_root,
            Some(want_full_access),
        )
        .await
        .map_err(SessionDispatchError::Operation)
    }

    async fn recycle_idle_zero_turn_session(
        &self,
        binding_id: &BindingId,
        owner: RuntimeOwner,
        project_generation: ProjectGeneration,
        want_full_access: bool,
        project_root: Option<BindingProjectRoot>,
    ) -> Result<RuntimeOwner, SessionDispatchError> {
        let prior_model_id = sage_acp_store::durable_session_row(
            &self.database,
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
            owner.session_id.as_str(),
        )
        .ok()
        .flatten()
        .and_then(|row| row.model_id)
        .and_then(|model| ModelId::new("modelId", model).ok());
        let close_rev =
            fresh_projection_revision(&self.database, &owner.project_id, &owner.chat_id)?;
        let close_cmd = CloseSessionCommand {
            project_id: owner.project_id.clone(),
            chat_id: owner.chat_id.clone(),
            expected_projection_revision: close_rev,
            client_intent_id: ClientIntentId::new(),
            session_id: owner.session_id.clone(),
            runtime_epoch: owner.runtime_epoch,
            now_millis: sage_core::time::now_millis(),
        };
        sage_core::blocking::in_place(|| self.close_session(close_cmd))
            .map_err(SessionDispatchError::Operation)?;
        let admitted_start = self
            .resolve_session_binding(binding_id)
            .map_err(|_| SessionDispatchError::Binding)?;
        let project_root = match project_root {
            Some(root) => root,
            None => resolve_project_root(
                &self.database,
                &admitted_start,
                &owner.project_id,
                project_generation,
            )?,
        };
        let model_id =
            prior_model_id.filter(|model| admitted_start.accepts_launch_model(model.as_str()));
        let canonical_binding = BindingId::new("bindingId", admitted_start.binding_id())
            .map_err(|_| SessionDispatchError::Operation(CodexSessionError::Intent))?;
        let start_rev =
            fresh_projection_revision(&self.database, &owner.project_id, &owner.chat_id)?;
        let started = self
            .start_session(
                admitted_start,
                &project_root,
                StartSessionCommand {
                    project_id: owner.project_id.clone(),
                    chat_id: owner.chat_id.clone(),
                    expected_projection_revision: start_rev,
                    client_intent_id: ClientIntentId::new(),
                    binding_id: canonical_binding,
                    binding_digest: String::new(),
                    harness_version: None,
                    model_id,
                    now_millis: sage_core::time::now_millis(),
                },
            )
            .await
            .map_err(SessionDispatchError::Operation)?;
        let next_epoch = super::next_runtime_epoch(&self.database, &started.session_id)
            .map_err(SessionDispatchError::Operation)?;
        let admitted_act = self
            .resolve_session_binding(binding_id)
            .map_err(|_| SessionDispatchError::Binding)?;
        let artifact_digest = admitted_act.identity().artifact_digest.to_owned();
        let activate = ActivateSessionCommand {
            project_id: owner.project_id,
            chat_id: owner.chat_id,
            expected_projection_revision: started.projection_revision,
            client_intent_id: ClientIntentId::new(),
            session_id: started.session_id,
            runtime_epoch: next_epoch,
            artifact_digest,
            now_millis: sage_core::time::now_millis(),
        };
        self.activate_head_session_with_full_access(
            admitted_act,
            activate,
            project_root,
            Some(want_full_access),
        )
        .await
        .map_err(SessionDispatchError::Operation)
    }

    pub(crate) fn recycle_for_access_mode_if_needed(
        &self,
        binding_id: &BindingId,
        mut intent: HostPromptIntent,
    ) -> Result<HostPromptIntent, PromptSendError<SessionDispatchError>> {
        let owner = intent.owner();
        let next = run_async_in_place(self.ensure_access_mode_runtime(
            binding_id,
            owner.clone(),
            intent.command.project_generation,
            intent.access_mode,
            None,
        ))
        .map_err(PromptSendError::not_started)?;
        if next != owner {
            let post_rev =
                fresh_projection_revision(&self.database, &next.project_id, &next.chat_id)
                    .map_err(PromptSendError::not_started)?;
            intent.command.session_id = next.session_id;
            intent.command.runtime_epoch = next.runtime_epoch;
            intent.command.expected_projection_revision = post_rev;
        }
        Ok(intent)
    }
}

fn resolve_project_root(
    database: &Database,
    admitted: &crate::service::registry::AdmittedBindingRecord<'_>,
    project_id: &SageProjectId,
    generation: ProjectGeneration,
) -> Result<BindingProjectRoot, SessionDispatchError> {
    let roots = DatabaseProjectRoots {
        project_id,
        generation,
    };
    admitted
        .project_root(database, &roots)
        .map_err(|_| SessionDispatchError::Operation(CodexSessionError::Intent))
}

fn fresh_projection_revision(
    database: &Database,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
) -> Result<ProjectionRevision, SessionDispatchError> {
    let raw =
        sage_acp_store::chat_projection_revision(database, project_id.as_str(), chat_id.as_str())
            .map_err(|_| SessionDispatchError::Operation(CodexSessionError::Recovery))?
            .ok_or(SessionDispatchError::Operation(CodexSessionError::Intent))?;
    ProjectionRevision::new(raw.max(0) as u64)
        .map_err(|_| SessionDispatchError::Operation(CodexSessionError::Intent))
}

pub(in crate::service) fn run_async_in_place<F>(future: F) -> F::Output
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
