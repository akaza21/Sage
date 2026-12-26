use std::sync::Arc;

use sage_acp_core::{ActivationMode, ChatRuntimeRelease};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::SafeText,
    intent::{ExternalId, ModelId},
    scheduler::RuntimeOwner,
};
use sage_acp_runtime::ActivationIntent;
use sage_acp_store::{
    ActivateSessionCommand, DurableSessionRow, SessionMutation, StartSessionCommand,
};

use super::{
    AcpService, CodexSessionError,
    registry::{AdmittedBindingRecord, BindingProjectRoot},
};

pub(super) struct PreparedActivation {
    pub(super) owner: RuntimeOwner,
    pub(super) runtime: sage_acp_core::NativeRuntime,
    pub(super) intent: ActivationIntent,
    pub(super) launched_full_access: bool,
    #[cfg(windows)]
    pub(super) browser_mcp_guard: Option<super::host::McpListenerGuard>,
    pub(super) agents_mcp_guard: Option<super::host::McpListenerGuard>,
    pub(super) artifacts_mcp_guard: Option<super::host::McpListenerGuard>,
}

impl AcpService {
    fn admit_session_start(
        &self,
        admitted: &AdmittedBindingRecord<'_>,
        project_root: &BindingProjectRoot,
        command: &mut StartSessionCommand,
    ) -> Result<(), CodexSessionError> {
        let identity = admitted.identity();
        if command.binding_id.as_str() != admitted.binding_id() {
            return Err(CodexSessionError::Intent);
        }
        project_root
            .revalidate()
            .map_err(|_| CodexSessionError::Intent)?;
        command.binding_digest = identity.binding_digest_hex.to_owned();
        command.harness_version = (!identity.harness_version.is_empty())
            .then(|| SafeText::new("harnessVersion", identity.harness_version))
            .transpose()
            .map_err(|_| CodexSessionError::Intent)?;
        let model = command.model_id.as_ref();
        if !admitted.has_model_discovery() {
            let offered = model.is_none_or(|model| admitted.accepts_launch_model(model.as_str()));
            return offered.then_some(()).ok_or(CodexSessionError::ModelGone);
        }
        self.codex_discovery.validate_session_model(
            &project_root.primary,
            admitted.binding_id(),
            identity.binding_digest,
            model,
        )
    }

    pub async fn start_session(
        &self,
        admitted: AdmittedBindingRecord<'_>,
        project_root: &BindingProjectRoot,
        mut command: StartSessionCommand,
    ) -> Result<SessionMutation, CodexSessionError> {
        self.admit_session_start(&admitted, project_root, &mut command)?;
        Ok(self.session_starts.start_session(command).await?)
    }

    pub fn launch_model(
        &self,
        admitted: &AdmittedBindingRecord<'_>,
        project_root: &BindingProjectRoot,
        model: Option<&ModelId>,
    ) -> Option<sage_domain::harness::ModelOption> {
        if admitted.has_model_discovery() {
            return self.codex_discovery.launch_model(
                &project_root.primary,
                admitted.binding_id(),
                admitted.identity().binding_digest,
                model,
            );
        }
        let models = admitted.launch_models(false)?;
        sage_domain::harness::ModelOption::launched(&models, model.map(|model| model.as_str()))
            .cloned()
    }

    #[cfg(test)]
    pub(crate) fn prepare_session_activation_override_args_for_test(
        &self,
        admitted: AdmittedBindingRecord<'_>,
        command: ActivateSessionCommand,
        project_root: BindingProjectRoot,
        full_access_override: Option<bool>,
    ) -> Result<(bool, Vec<String>), CodexSessionError> {
        let (_, mut prepared) = self.prepare_session_activation_with_full_access(
            admitted,
            command,
            project_root,
            full_access_override,
        )?;
        let spec = prepared
            .runtime
            .launch_spec()
            .map_err(CodexSessionError::from_launch_preparation)?;
        let args = spec
            .fixed_args
            .as_slice()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        Ok((prepared.launched_full_access, args))
    }

    pub(super) fn prepare_session_activation_with_full_access(
        &self,
        admitted: AdmittedBindingRecord<'_>,
        mut command: ActivateSessionCommand,
        project_root: BindingProjectRoot,
        full_access_override: Option<bool>,
    ) -> Result<(ActivateSessionCommand, PreparedActivation), CodexSessionError> {
        let identity = admitted.identity();
        if !project_root.project_matches(&command.owner.project_id) {
            return Err(CodexSessionError::Intent);
        }
        project_root.revalidate().map_err(|_| {
            CodexSessionError::LaunchSetup(super::CodexLaunchSetupError::ProjectRoot)
        })?;
        let owner = command.owner.clone();
        let session = load_durable_session(&self.database, &owner)?;
        validate_session_identity(
            &session,
            admitted.binding_id(),
            identity.binding_digest_hex,
            identity.harness_version,
        )?;
        let model = session
            .model_id
            .clone()
            .map(|value| ModelId::new("modelId", value))
            .transpose()
            .map_err(|_| CodexSessionError::Intent)?;
        let native_root = project_root
            .native_root()
            .map_err(|_| CodexSessionError::Intent)?;
        let rewind_at = pending_cut(&self.database, &owner)?;
        let mode = activation_mode(session, native_root, model, rewind_at)?;
        let ceiling = admitted
            .supported_capabilities()
            .map_err(CodexSessionError::Binding)?;
        command.artifact_digest = identity.artifact_digest.to_owned();
        let intent = ActivationIntent {
            binding_digest: identity.binding_digest,
            artifact_digest: command.artifact_digest.clone(),
            owner: owner.clone(),
            mode,
            curated_ceiling: ceiling.clone(),
            sage_policy: ceiling,
        };
        #[cfg(windows)]
        let (mut mcp, browser_mcp_guard) = self.admit_browser_mcp(&owner, &*admitted.agent);
        #[cfg(not(windows))]
        let mut mcp = sage_acp_core::McpAdmission::default();
        let live_access_mode = self.live_access_mode(&owner);
        let wants_full_access = full_access_override
            .unwrap_or_else(|| live_access_mode() == SessionAccessMode::FullAccess);
        let agents_mcp_guard = self.try_attach_agents_mcp(&owner, live_access_mode, &mut mcp);
        let artifacts_mcp_guard = self.attach_artifacts_mcp(&owner, &mut mcp);
        let launched_full_access = wants_full_access && admitted.has_full_access_launch_arg();
        let runtime = admitted
            .into_factory(project_root, mcp, launched_full_access)
            .construct(owner.runtime_epoch, owner.session_id.clone())
            .map_err(CodexSessionError::from_launch_preparation)?;
        let prepared = PreparedActivation {
            owner,
            runtime,
            intent,
            launched_full_access,
            #[cfg(windows)]
            browser_mcp_guard,
            agents_mcp_guard,
            artifacts_mcp_guard,
        };
        Ok((command, prepared))
    }

    fn live_access_mode(
        &self,
        owner: &RuntimeOwner,
    ) -> Arc<dyn Fn() -> SessionAccessMode + Send + Sync> {
        let access = sage_core::sync::lock(&self.harness_access).clone();
        let owner = owner.clone();
        let current = move || Some(access.as_ref()?(&owner)?.0);
        let at_start = current().unwrap_or(SessionAccessMode::ReadOnly);
        Arc::new(move || current().unwrap_or(at_start))
    }

    #[cfg(windows)]
    fn admit_browser_mcp(
        &self,
        owner: &RuntimeOwner,
        agent: &dyn super::registry::AdmittedAgent,
    ) -> (
        sage_acp_core::McpAdmission,
        Option<super::host::McpListenerGuard>,
    ) {
        let (mcp, guard) = self.prepare_browser_mcp(owner);
        if guard.is_none() && self.browser_host().is_none() {
            return (mcp, guard);
        }
        let notice = agent.browser_mcp_version_notice().or_else(|| {
            guard.is_none().then_some(
                "Browser tools are unavailable for this chat because the browser helper could not be prepared. You can continue chatting.",
            )
        });
        match notice {
            Some(notice) => (
                sage_acp_core::McpAdmission::without_browser_tools(notice),
                None,
            ),
            None => (mcp, guard),
        }
    }
}

pub(super) fn binding_of(
    database: &sage_db::database::Database,
    owner: &RuntimeOwner,
) -> Option<String> {
    load_durable_session(database, owner)
        .ok()
        .map(|session| session.binding_id)
}

fn load_durable_session(
    database: &sage_db::database::Database,
    owner: &RuntimeOwner,
) -> Result<DurableSessionRow, CodexSessionError> {
    sage_acp_store::durable_session_row(
        database,
        owner.project_id.as_str(),
        owner.chat_id.as_str(),
        owner.session_id.as_str(),
    )
    .map_err(|_| CodexSessionError::Intent)?
    .ok_or(CodexSessionError::Intent)
}

fn release_refusal(release: ChatRuntimeRelease, running: &'static str) -> CodexSessionError {
    match release {
        ChatRuntimeRelease::TurnRunning => CodexSessionError::PromptRefused(running),
        ChatRuntimeRelease::LaneBusy
        | ChatRuntimeRelease::ControlRunning
        | ChatRuntimeRelease::Unsettled => CodexSessionError::Recovery,
    }
}

fn pending_cut(
    database: &sage_db::database::Database,
    owner: &RuntimeOwner,
) -> Result<Option<String>, CodexSessionError> {
    let rewind = sage_acp_store::load_pending_thread_rewind(database, owner.session_id.as_str())
        .map_err(|_| CodexSessionError::Intent)?;
    rewind
        .filter(|rewind| rewind.thread == sage_acp_store::UndoneThread::Cut)
        .map(|rewind| rewind.cut_at.ok_or(CodexSessionError::RewindUnavailable))
        .transpose()
}

fn activation_mode(
    session: DurableSessionRow,
    native_root: String,
    model: Option<ModelId>,
    rewind_at: Option<String>,
) -> Result<ActivationMode, CodexSessionError> {
    let thread = |external: String| {
        ExternalId::new("externalSessionId", external).map_err(|_| CodexSessionError::Intent)
    };
    Ok(
        match (
            session.state.as_str(),
            session.residency.as_str(),
            session.external_session_id,
            session.resumed_thread,
        ) {
            ("created", "cold", None, None) => ActivationMode::New { native_root, model },
            ("created", "cold", None, Some(external)) => ActivationMode::Resume {
                external_session_id: thread(external)?,
                native_root,
                model,
                rewind_at: None,
            },
            ("ready", "cold", Some(external), _) => ActivationMode::Resume {
                external_session_id: thread(external)?,
                native_root,
                model,
                rewind_at,
            },
            _ => return Err(CodexSessionError::Intent),
        },
    )
}

fn validate_session_identity(
    session: &DurableSessionRow,
    binding_id: &str,
    binding_digest: &str,
    harness_version: &str,
) -> Result<(), CodexSessionError> {
    if binding_id == sage_binding_claude::sdk::CLAUDE_SDK_BINDING_ID
        && (session.binding_id == binding_id
            || session.binding_id == sage_binding_claude::LEGACY_CLAUDE_BINDING_ID)
    {
        return Ok(());
    }
    if session.binding_id != binding_id {
        return Err(CodexSessionError::Intent);
    }
    let used = session.harness_version.as_deref().unwrap_or_default();
    if session.binding_digest == binding_digest && used == harness_version {
        return Ok(());
    }
    if session.external_session_id.is_none() && session.resumed_thread.is_none() {
        return Err(CodexSessionError::LaunchSetup(
            super::CodexLaunchSetupError::RunnerStartSessionNotFound,
        ));
    }
    if head_continuation::precedes(harness_version, used) {
        return Err(CodexSessionError::OlderAgent {
            used: used.to_owned(),
            installed: harness_version.to_owned(),
        });
    }
    Err(CodexSessionError::OtherAgentCopy)
}

mod access_recycle;
pub(in crate::service) use access_recycle::run_async_in_place;
mod head_continuation;
mod switch;
pub(super) use head_continuation::next_runtime_epoch;
