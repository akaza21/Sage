use crate::bindings::runtime::NativeRuntime;
use sage_acp_core::ActivationMode;
use sage_acp_protocol::{
    contract::SafeText,
    intent::{ExternalId, ModelId},
    scheduler::RuntimeOwner,
};
use sage_acp_runtime::ActivationIntent;
use sage_acp_store::{ActivateSessionCommand, SessionMutation, StartSessionCommand};

use super::{AcpService, CodexSessionError};

pub(super) struct PreparedActivation {
    pub(super) owner: RuntimeOwner,
    pub(super) runtime: NativeRuntime,
    pub(super) intent: ActivationIntent,
    pub(super) launched_full_access: bool,
    #[cfg(windows)]
    pub(super) browser_mcp_guard: Option<super::host::McpListenerGuard>,
    pub(super) agents_mcp_guard: Option<super::host::McpListenerGuard>,
    pub(super) artifacts_mcp_guard: Option<super::host::McpListenerGuard>,
    #[cfg(any(debug_assertions, feature = "diagnostics"))]
    pub(super) harness_version: String,
}

struct DurableSession {
    binding_id: String,
    binding_digest: String,
    harness_version: Option<String>,
    model_id: Option<String>,
    external_session_id: Option<String>,
    resumed_thread: Option<String>,
    state: String,
    residency: String,
}

impl AcpService {
    fn admit_session_model(
        &self,
        admitted: &crate::service::registry::AdmittedBindingRecord<'_>,
        project_root: &crate::service::registry::BindingProjectRoot,
        command: &StartSessionCommand,
    ) -> Result<(), CodexSessionError> {
        let model = command.model_id.as_ref();
        if !admitted
            .has_model_discovery()
            .map_err(CodexSessionError::Binding)?
        {
            let offered = model.is_none_or(|model| admitted.accepts_launch_model(model.as_str()));
            return offered.then_some(()).ok_or(CodexSessionError::ModelGone);
        }
        self.codex_discovery.validate_session_model(
            project_root
                .codex_project_root()
                .map_err(|_| CodexSessionError::Intent)?,
            &command.binding_id,
            admitted.identity().binding_digest,
            model,
        )
    }

    pub async fn start_session(
        &self,
        admitted: crate::service::registry::AdmittedBindingRecord<'_>,
        project_root: &crate::service::registry::BindingProjectRoot,
        mut command: StartSessionCommand,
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
        self.session_starts
            .start_session(command)
            .await
            .map_err(Into::into)
    }

    pub fn launch_model(
        &self,
        admitted: &crate::service::registry::AdmittedBindingRecord<'_>,
        project_root: &crate::service::registry::BindingProjectRoot,
        model: Option<&sage_acp_protocol::intent::ModelId>,
    ) -> Option<sage_domain::harness::ModelOption> {
        if admitted.has_model_discovery().ok()? {
            let binding_id =
                sage_acp_protocol::intent::BindingId::new("bindingId", admitted.binding_id())
                    .ok()?;
            return self.codex_discovery.launch_model(
                project_root.codex_project_root().ok()?,
                &binding_id,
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
        admitted: crate::service::registry::AdmittedBindingRecord<'_>,
        command: ActivateSessionCommand,
        project_root: crate::service::registry::BindingProjectRoot,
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
        admitted: crate::service::registry::AdmittedBindingRecord<'_>,
        mut command: ActivateSessionCommand,
        project_root: crate::service::registry::BindingProjectRoot,
        full_access_override: Option<bool>,
    ) -> Result<(ActivateSessionCommand, PreparedActivation), CodexSessionError> {
        self.prepare_session_activation_inner(
            admitted,
            &mut command,
            project_root,
            full_access_override,
            #[cfg(windows)]
            |owner| self.prepare_browser_mcp(owner),
        )
        .map(|prepared| (command, prepared))
    }

    fn prepare_session_activation_inner(
        &self,
        admitted: crate::service::registry::AdmittedBindingRecord<'_>,
        command: &mut ActivateSessionCommand,
        project_root: crate::service::registry::BindingProjectRoot,
        full_access_override: Option<bool>,
        #[cfg(windows)] prepare_browser: impl FnOnce(
            &RuntimeOwner,
        ) -> (
            sage_acp_core::McpAdmission,
            Option<super::host::McpListenerGuard>,
        ),
    ) -> Result<PreparedActivation, CodexSessionError> {
        let registered_binding_id = admitted.binding_id();
        let identity = admitted.identity();
        if !project_root.project_matches(&command.project_id) {
            return Err(CodexSessionError::Intent);
        }
        project_root.revalidate().map_err(|_| {
            CodexSessionError::LaunchSetup(super::CodexLaunchSetupError::ProjectRoot)
        })?;
        let owner = RuntimeOwner {
            project_id: command.project_id.clone(),
            chat_id: command.chat_id.clone(),
            session_id: command.session_id.clone(),
            runtime_epoch: command.runtime_epoch,
        };
        let session = load_durable_session(
            &self.database,
            &owner.project_id,
            &owner.chat_id,
            &owner.session_id,
        )?;
        validate_session_identity(
            &session,
            registered_binding_id,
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
            project_id: owner.project_id.clone(),
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
            runtime_epoch: owner.runtime_epoch,
            mode,
            curated_ceiling: ceiling.clone(),
            sage_policy: ceiling,
        };
        #[cfg(any(debug_assertions, feature = "diagnostics"))]
        let harness_version = identity.harness_version.to_owned();
        #[cfg(windows)]
        let (mut mcp, mut browser_mcp_guard) = prepare_browser(&owner);
        #[cfg(windows)]
        {
            let browser_available = browser_mcp_guard.is_some() || self.browser_host().is_some();
            if browser_available {
                let notice = admitted.browser_mcp_version_notice().or_else(|| {
                    browser_mcp_guard.is_none().then_some(
                        "Browser tools are unavailable for this chat because the browser helper could not be prepared. You can continue chatting.",
                    )
                });
                if let Some(notice) = notice {
                    mcp = sage_acp_core::McpAdmission::without_browser_tools(notice);
                    drop(browser_mcp_guard.take());
                }
            }
        }
        #[cfg(not(windows))]
        let mut mcp = sage_acp_core::McpAdmission::default();
        let access_provider = self
            .lanes()
            .find_map(|lane| lane.runtime.harness_access.get());
        let caller_access_mode = access_provider
            .as_ref()
            .and_then(|access| access(&owner))
            .map_or(
                sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly,
                |(access_mode, ..)| access_mode,
            );
        let live_access_mode: std::sync::Arc<
            dyn Fn() -> sage_acp_protocol::access_mode::SessionAccessMode + Send + Sync,
        > = {
            let owner_for_access = owner.clone();
            std::sync::Arc::new(move || {
                access_provider
                    .as_ref()
                    .and_then(|access| access(&owner_for_access))
                    .map_or(caller_access_mode, |(access_mode, ..)| access_mode)
            })
        };
        let agents_mcp_guard = self.try_attach_agents_mcp(&owner, live_access_mode, &mut mcp);
        let artifacts_mcp_guard = self.attach_artifacts_mcp(&owner, &mut mcp);
        let wants_full_access = full_access_override.unwrap_or(
            caller_access_mode == sage_acp_protocol::access_mode::SessionAccessMode::FullAccess,
        );
        let launched_full_access = wants_full_access && admitted.has_full_access_launch_arg();
        let runtime = admitted
            .into_factory_with_full_access(project_root, mcp, launched_full_access)
            .construct(owner.runtime_epoch, owner.session_id.clone())
            .map_err(CodexSessionError::from_launch_preparation)?
            .into_lanes();
        Ok(PreparedActivation {
            owner,
            runtime,
            intent,
            launched_full_access,
            #[cfg(windows)]
            browser_mcp_guard,
            agents_mcp_guard,
            artifacts_mcp_guard,
            #[cfg(any(debug_assertions, feature = "diagnostics"))]
            harness_version,
        })
    }
}

pub(super) fn binding_of(
    database: &sage_db::database::Database,
    owner: &RuntimeOwner,
) -> Option<String> {
    load_durable_session(
        database,
        &owner.project_id,
        &owner.chat_id,
        &owner.session_id,
    )
    .ok()
    .map(|session| session.binding_id)
}

fn load_durable_session(
    database: &sage_db::database::Database,
    project_id: &sage_acp_protocol::contract::SageProjectId,
    chat_id: &sage_acp_protocol::contract::SageChatId,
    session_id: &sage_acp_protocol::contract::SageAgentSessionId,
) -> Result<DurableSession, CodexSessionError> {
    let row = sage_acp_store::durable_session_row(
        database,
        project_id.as_str(),
        chat_id.as_str(),
        session_id.as_str(),
    )
    .map_err(|_| CodexSessionError::Intent)?
    .ok_or(CodexSessionError::Intent)?;
    Ok(DurableSession {
        binding_id: row.binding_id,
        binding_digest: row.binding_digest,
        harness_version: row.harness_version,
        model_id: row.model_id,
        external_session_id: row.external_session_id,
        state: row.state,
        residency: row.residency,
        resumed_thread: row.resumed_thread,
    })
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
    session: DurableSession,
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
    session: &DurableSession,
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
    if session.binding_id != binding_id
        || session.binding_digest != binding_digest
        || session.harness_version.as_deref().unwrap_or_default() != harness_version
    {
        return Err(CodexSessionError::Intent);
    }
    Ok(())
}

mod access_recycle;
pub(in crate::service) use access_recycle::run_async_in_place;
mod head_continuation;
mod switch;
pub(super) use head_continuation::{next_runtime_epoch, store_error};
