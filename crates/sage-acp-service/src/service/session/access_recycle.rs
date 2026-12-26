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
use sage_core::time::now_millis;
use sage_db::database::Database;
use sage_project::{ProjectRootAcquisitionError, ProjectRootAuthority};
use sage_workbench_store::ProjectRegistryStore;

use crate::service::{
    AcpService, CodexSessionError, SessionDispatchError,
    project_roots::ProjectRoots,
    registry::{AdmittedBindingRecord, BindingProjectRoot},
};

const STOP_FIRST: &str = "Stop the running turn before changing access mode.";

struct Recycle<'a> {
    service: &'a AcpService,
    binding_id: &'a BindingId,
    owner: RuntimeOwner,
    generation: ProjectGeneration,
    full_access: bool,
}

impl ProjectRoots for Recycle<'_> {
    fn project_id(&self) -> &SageProjectId {
        &self.owner.project_id
    }

    fn root_authority(
        &self,
        database: &Database,
        root_id: &SageRootId,
    ) -> Result<ProjectRootAuthority, ProjectRootAcquisitionError> {
        database.project_root_authority_for(self.project_id(), self.generation, root_id)
    }
}

impl<'a> Recycle<'a> {
    async fn resumable(
        self,
        project_root: Option<BindingProjectRoot>,
    ) -> Result<RuntimeOwner, SessionDispatchError> {
        let (project, chat) = (&self.owner.project_id, &self.owner.chat_id);
        self.service
            .release_chat_runtime_until(
                project,
                chat,
                sage_acp_runtime::RuntimeHost::close_deadline(),
                || true,
            )
            .await
            .map_err(|release| super::release_refusal(release, STOP_FIRST))?;
        let (admitted, project_root) = self.admit(project_root)?;
        let revision = self.revision()?;
        self.activate(
            admitted,
            self.owner.session_id.clone(),
            revision,
            project_root,
        )
        .await
    }

    async fn unstarted(
        self,
        project_root: Option<BindingProjectRoot>,
    ) -> Result<RuntimeOwner, SessionDispatchError> {
        let model = super::load_durable_session(&self.service.database, &self.owner)
            .ok()
            .and_then(|row| ModelId::new("modelId", row.model_id?).ok());
        let close = CloseSessionCommand {
            owner: self.owner.clone(),
            expected_projection_revision: self.revision()?,
            client_intent_id: ClientIntentId::new(),
            now_millis: now_millis(),
        };
        sage_core::blocking::in_place(|| self.service.close_session(close))?;
        let (admitted, project_root) = self.admit(project_root)?;
        let start = StartSessionCommand {
            project_id: self.owner.project_id.clone(),
            chat_id: self.owner.chat_id.clone(),
            expected_projection_revision: self.revision()?,
            client_intent_id: ClientIntentId::new(),
            binding_id: BindingId::new("bindingId", admitted.binding_id())
                .map_err(|_| CodexSessionError::Intent)?,
            binding_digest: String::new(),
            harness_version: None,
            model_id: model.filter(|model| admitted.accepts_launch_model(model.as_str())),
            now_millis: now_millis(),
        };
        let started = self
            .service
            .start_session(admitted, &project_root, start)
            .await?;
        self.activate(
            self.service.admit_dispatch(self.binding_id)?,
            started.session_id,
            started.projection_revision,
            project_root,
        )
        .await
    }

    fn admit(
        &self,
        project_root: Option<BindingProjectRoot>,
    ) -> Result<(AdmittedBindingRecord<'a>, BindingProjectRoot), SessionDispatchError> {
        let admitted = self.service.admit_dispatch(self.binding_id)?;
        let project_root = project_root
            .map_or_else(|| admitted.project_root(&self.service.database, self), Ok)
            .map_err(|_| CodexSessionError::Intent)?;
        Ok((admitted, project_root))
    }

    async fn activate(
        &self,
        admitted: AdmittedBindingRecord<'_>,
        session_id: sage_acp_protocol::contract::SageAgentSessionId,
        expected_projection_revision: ProjectionRevision,
        project_root: BindingProjectRoot,
    ) -> Result<RuntimeOwner, SessionDispatchError> {
        let activate = ActivateSessionCommand {
            owner: RuntimeOwner {
                runtime_epoch: super::next_runtime_epoch(&self.service.database, &session_id)?,
                session_id,
                ..self.owner.clone()
            },
            expected_projection_revision,
            client_intent_id: ClientIntentId::new(),
            artifact_digest: admitted.identity().artifact_digest.to_owned(),
            now_millis: now_millis(),
        };
        let activated = self
            .service
            .activate_head_session_with_full_access(
                admitted,
                activate,
                project_root,
                Some(self.full_access),
            )
            .await?;
        Ok(activated)
    }

    fn revision(&self) -> Result<ProjectionRevision, CodexSessionError> {
        self.service
            .projection_revision(&self.owner.project_id, &self.owner.chat_id)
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
        generation: ProjectGeneration,
        access_mode: SessionAccessMode,
        project_root: Option<BindingProjectRoot>,
    ) -> Result<RuntimeOwner, SessionDispatchError> {
        let admitted = self.admit_dispatch(binding_id)?;
        if !admitted.has_full_access_launch_arg() {
            return Ok(owner);
        }
        let full_access = access_mode == SessionAccessMode::FullAccess;
        {
            let Some(lane) = self
                .lane_for(&owner)
                .filter(|lane| lane.runtime.launched_full_access() != full_access)
            else {
                return Ok(owner);
            };
            if lane
                .scheduler
                .active()
                .is_some_and(|active| active.tree == owner && active.turn_reserved)
            {
                return Err(CodexSessionError::PromptRefused(STOP_FIRST).into());
            }
        }
        let has_completed_turn = self.runtime_has_completed_turn(&owner);
        tracing::info!(
            session_id = owner.session_id.as_str(),
            from_full_access = !full_access,
            to_full_access = full_access,
            has_completed_turn,
            "recycling live ACP runtime for access mode launch-flag transition"
        );
        let recycle = Recycle {
            service: self,
            binding_id,
            owner,
            generation,
            full_access,
        };
        if has_completed_turn {
            recycle.resumable(project_root).await
        } else {
            recycle.unstarted(project_root).await
        }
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
            intent.command.expected_projection_revision = self
                .projection_revision(&next.project_id, &next.chat_id)
                .map_err(|error| PromptSendError::not_started(error.into()))?;
            intent.command.owner.session_id = next.session_id;
            intent.command.owner.runtime_epoch = next.runtime_epoch;
        }
        Ok(intent)
    }

    pub(in crate::service) fn admit_dispatch(
        &self,
        binding_id: &BindingId,
    ) -> Result<AdmittedBindingRecord<'_>, SessionDispatchError> {
        self.resolve_session_binding(binding_id)
            .map_err(|_| SessionDispatchError::Binding)
    }

    pub(super) fn projection_revision(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
    ) -> Result<ProjectionRevision, CodexSessionError> {
        let revision = sage_acp_store::chat_projection_revision(
            &self.database,
            project.as_str(),
            chat.as_str(),
        )
        .map_err(|_| CodexSessionError::Recovery)?
        .ok_or(CodexSessionError::Intent)?;
        ProjectionRevision::new(revision.max(0) as u64).map_err(|_| CodexSessionError::Intent)
    }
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
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        }),
        Err(_) => sage_core::rt::block_on(future),
    }
}
