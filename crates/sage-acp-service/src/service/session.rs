use rusqlite::{OptionalExtension, params};

use crate::{
    bindings::runtime::NativeRuntime,
    runtime::{ActivationIntent, ActivationMode},
};
use sage_acp_protocol::{
    contract::SafeText,
    intent::{ExternalId, ModelId},
    scheduler::RuntimeOwner,
};
use sage_acp_store::store::{ActivateSessionCommand, SessionMutation, StartSessionCommand};

use super::{AcpService, CodexSessionError};

pub(super) struct PreparedActivation {
    pub(super) owner: RuntimeOwner,
    pub(super) runtime: NativeRuntime,
    pub(super) intent: ActivationIntent,
    #[cfg(windows)]
    pub(super) browser_mcp_guard: Option<super::host::McpListenerGuard>,
    pub(super) agents_mcp_guard: Option<super::host::McpListenerGuard>,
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
    #[cfg(all(test, windows))]
    pub async fn start_codex_session(
        &self,
        project_root: &sage_binding_codex::CodexProjectRootAuthority,
        command: StartSessionCommand,
    ) -> Result<SessionMutation, CodexSessionError> {
        let admitted = self
            .refresh_codex_binding()
            .map_err(CodexSessionError::Binding)?;
        self.start_session(
            admitted,
            &crate::service::registry::BindingProjectRoot::Codex(project_root.clone_for_test()),
            command,
        )
        .await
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

    pub(super) fn prepare_session_activation(
        &self,
        admitted: crate::service::registry::AdmittedBindingRecord<'_>,
        mut command: ActivateSessionCommand,
        project_root: crate::service::registry::BindingProjectRoot,
    ) -> Result<(ActivateSessionCommand, PreparedActivation), CodexSessionError> {
        self.prepare_session_activation_inner(
            admitted,
            &mut command,
            project_root,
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
        #[cfg(windows)] prepare_browser: impl FnOnce(
            &RuntimeOwner,
        ) -> (
            sage_acp_core::mcp::McpAdmission,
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
            .map_err(|error| CodexSessionError::Binding(error.into()))?;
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
                    mcp = sage_acp_core::mcp::McpAdmission::without_browser_tools(notice);
                    drop(browser_mcp_guard.take());
                }
            }
        }
        #[cfg(not(windows))]
        let mut mcp = sage_acp_core::mcp::McpAdmission::default();
        let agents_mcp_guard = self
            .agents_host()
            .and_then(|host| host.attach_agents_mcp(&self.database, &owner, &mut mcp));
        let runtime = admitted
            .into_factory(project_root, mcp)
            .construct(owner.runtime_epoch, owner.session_id.clone())
            .map_err(CodexSessionError::from_launch_preparation)?
            .into_lanes();
        Ok(PreparedActivation {
            owner,
            runtime,
            intent,
            #[cfg(windows)]
            browser_mcp_guard,
            agents_mcp_guard,
            #[cfg(any(debug_assertions, feature = "diagnostics"))]
            harness_version,
        })
    }
}

fn load_durable_session(
    database: &sage_db::database::Database,
    project_id: &sage_acp_protocol::contract::SageProjectId,
    chat_id: &sage_acp_protocol::contract::SageChatId,
    session_id: &sage_acp_protocol::contract::SageAgentSessionId,
) -> Result<DurableSession, CodexSessionError> {
    database
        .connection()
        .query_row(
            "SELECT s.binding_id,s.binding_digest,s.harness_version,s.model_id,
                    s.external_session_id,s.state,s.residency,earlier.external_session_id
             FROM agent_sessions s
             LEFT JOIN agent_sessions earlier ON earlier.id=s.resumes_session_id
             WHERE s.project_id=?1 AND s.chat_id=?2 AND s.id=?3",
            params![project_id.as_str(), chat_id.as_str(), session_id.as_str()],
            |row| {
                Ok(DurableSession {
                    binding_id: row.get(0)?,
                    binding_digest: row.get(1)?,
                    harness_version: row.get(2)?,
                    model_id: row.get(3)?,
                    external_session_id: row.get(4)?,
                    state: row.get(5)?,
                    residency: row.get(6)?,
                    resumed_thread: row.get(7)?,
                })
            },
        )
        .optional()
        .map_err(|_| CodexSessionError::Intent)?
        .ok_or(CodexSessionError::Intent)
}

fn pending_cut(
    database: &sage_db::database::Database,
    owner: &RuntimeOwner,
) -> Result<Option<String>, CodexSessionError> {
    let rewind = sage_acp_store::store::pending_thread_rewind(
        &database.connection(),
        owner.session_id.as_str(),
    )
    .map_err(|_| CodexSessionError::Intent)?;
    rewind
        .filter(|rewind| rewind.thread == sage_acp_store::store::UndoneThread::Cut)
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

mod head_continuation;
mod switch;
pub(super) use head_continuation::{next_runtime_epoch, store_error};

#[cfg(test)]
mod undo_tests;
#[cfg(test)]
mod version_tests;

#[cfg(all(test, windows))]
mod browser_mcp_tests;
#[cfg(all(test, windows))]
mod launch_failure_tests;
