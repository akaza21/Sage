use std::{
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

use tauri::{Emitter, Manager};

use crate::state::AppState;
use sage_acp_core::Prompt;
use sage_acp_core::{McpAdmission, McpEnv, McpServerDescriptor};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::RequiredText,
    intent::{BindingId, ModelId},
    scheduler::RuntimeOwner,
};

pub(crate) use super::host_turns::{cancel_child_chat_inner, cancel_delegated_descendants};
use super::host_turns::{run_child_turn, send_child_followup};
use sage_acp_core::AGENTS_MCP_SERVER_NAME;
use sage_acp_service::{
    AGENTS_MCP_BRIDGE_ARG, AgentsMcpServer, AgentsMcpTcpHost, AgentsOrchestrationPort,
    DELEGATED_SUBTHREADS_CHANGED_EVENT, DelegatedSubthreadsChangedV1, DelegationPortError,
    HarnessListing, MessageArgs, SpawnArgs, WaitArgs, access_mode_wire, clamp_access_mode,
    parse_access_mode,
};
use sage_workbench_store::{
    CreateSubthreadInput, DelegatedSubthreadRead, DelegatedSubthreadSummary, MAX_DELEGATION_DEPTH,
    WorkspaceMode, chat_delegation_depth, create_delegated_subthread, list_delegated_subthreads,
    mark_subthread_lifecycle, read_delegated_subthread, verify_parent_owns_child,
};

pub(crate) struct ServiceAgentsPort {
    app: tauri::AppHandle,
    owner: RuntimeOwner,
}

impl ServiceAgentsPort {
    pub(crate) fn new(app: tauri::AppHandle, owner: RuntimeOwner) -> Self {
        Self { app, owner }
    }

    fn parent_access_mode(&self, state: &AppState) -> SessionAccessMode {
        crate::commands::acp::session_access::harness_turn_grant(state, &self.owner)
            .map(|(mode, _)| mode)
            .unwrap_or(SessionAccessMode::ReadOnly)
    }

    fn emit_changed(&self, root_chat_id: &str, child_chat_id: &str) {
        let _ = self.app.emit(
            DELEGATED_SUBTHREADS_CHANGED_EVENT,
            DelegatedSubthreadsChangedV1 {
                project_id: self.owner.project_id.as_str().to_owned(),
                parent_chat_id: self.owner.chat_id.as_str().to_owned(),
                root_chat_id: root_chat_id.to_owned(),
                child_chat_id: child_chat_id.to_owned(),
            },
        );
    }
}

fn port_err(e: impl std::fmt::Display) -> DelegationPortError {
    DelegationPortError::Unavailable(e.to_string())
}

impl AgentsOrchestrationPort for ServiceAgentsPort {
    fn list_harnesses(&self) -> Result<Vec<HarnessListing>, DelegationPortError> {
        let state = self.app.state::<AppState>();
        let mut out = Vec::new();
        for def in state.harnesses.definitions() {
            if def.install_state != "available" {
                continue;
            }
            let Some(binding_id) = def.binding_id else {
                continue;
            };
            let models: Vec<String> = state
                .acp
                .resolve_session_binding(
                    &BindingId::new("bindingId", binding_id.clone())
                        .map_err(|_| DelegationPortError::Rejected("invalid binding"))?,
                )
                .ok()
                .and_then(|admitted| admitted.launch_models(false))
                .unwrap_or_default()
                .into_iter()
                .take(32)
                .map(|m| m.id)
                .collect();
            let default_model_id = models.first().cloned();
            out.push(HarnessListing {
                binding_id,
                name: def.name,
                default_model_id,
                models,
            });
        }
        Ok(out)
    }

    fn spawn_subthread(
        &self,
        args: SpawnArgs,
    ) -> Result<DelegatedSubthreadSummary, DelegationPortError> {
        let state = self.app.state::<AppState>();
        let parent_mode = self.parent_access_mode(&state);
        let requested_mode = args.access_mode.as_deref().and_then(parse_access_mode);
        let effective_mode = clamp_access_mode(parent_mode, requested_mode);
        let workspace_mode = args
            .workspace_mode
            .as_deref()
            .and_then(WorkspaceMode::parse)
            .unwrap_or(WorkspaceMode::ReadOnly);

        let fallback_binding =
            sage_acp_store::session_binding_id(&state.database, self.owner.session_id.as_str())
                .ok()
                .flatten();
        use DelegationPortError::Rejected as R;
        let binding_str = args
            .harness_id
            .clone()
            .or(fallback_binding)
            .ok_or(R("No admitted harness available for sub-thread"))?;
        let binding_id =
            BindingId::new("bindingId", binding_str.clone()).map_err(|_| R("Invalid harnessId"))?;
        let model_id = args
            .model_id
            .clone()
            .map(|m| ModelId::new("modelId", m))
            .transpose()
            .map_err(|_| R("Invalid modelId"))?;
        let effort = args
            .effort
            .clone()
            .map(|e| RequiredText::new("effort", e))
            .transpose()
            .map_err(|_| R("Invalid effort"))?;
        let prompt =
            Prompt::new("prompt", args.prompt).map_err(|_| R("Prompt is empty or too large"))?;

        let created = create_delegated_subthread(
            &state.database,
            CreateSubthreadInput {
                project_id: self.owner.project_id.as_str(),
                parent_chat_id: self.owner.chat_id.as_str(),
                parent_turn_id: None,
                title: &args.title,
                role: args.role.as_deref().unwrap_or(""),
                binding_id: Some(binding_str.as_str()),
                model_id: args.model_id.as_deref(),
                access_mode: access_mode_wire(effective_mode),
                workspace_mode,
            },
        )
        .map_err(port_err)?;
        if !effective_mode.needs_confirmation() {
            let _ = state.settings.set_chat_access(
                &created.child_chat_id,
                effective_mode,
                sage_core::time::now_millis(),
            );
        }
        self.emit_changed(&created.root_chat_id, &created.child_chat_id);

        let app = self.app.clone();
        let project_id = self.owner.project_id.clone();
        let child_id = created.child_chat_id.clone();
        let root_id = created.root_chat_id.clone();
        let parent_id = self.owner.chat_id.as_str().to_owned();
        tauri::async_runtime::spawn(async move {
            let state = app.state::<AppState>();
            let ok = run_child_turn(
                &state,
                project_id.clone(),
                &child_id,
                binding_id,
                model_id,
                effort,
                prompt,
            )
            .await;
            if let Err(err) = ok {
                tracing::warn!(%err, child_chat_id = %child_id, "delegated subthread launch failed");
                let _ = mark_subthread_lifecycle(
                    &state.database,
                    project_id.as_str(),
                    &child_id,
                    "failed",
                );
            }
            let _ = app.emit(
                DELEGATED_SUBTHREADS_CHANGED_EVENT,
                DelegatedSubthreadsChangedV1 {
                    project_id: project_id.as_str().to_owned(),
                    parent_chat_id: parent_id,
                    root_chat_id: root_id,
                    child_chat_id: child_id,
                },
            );
        });

        let list = list_delegated_subthreads(
            &state.database,
            self.owner.project_id.as_str(),
            Some(self.owner.chat_id.as_str()),
        )
        .map_err(port_err)?;
        list.into_iter()
            .find(|item| item.child_chat_id == created.child_chat_id)
            .ok_or(R("Sub-thread disappeared after creation"))
    }

    fn message_subthread(
        &self,
        args: MessageArgs,
    ) -> Result<DelegatedSubthreadSummary, DelegationPortError> {
        let state = self.app.state::<AppState>();
        let owned = verify_parent_owns_child(
            &state.database,
            self.owner.project_id.as_str(),
            self.owner.chat_id.as_str(),
            &args.subthread_id,
        )
        .map_err(port_err)?;
        use DelegationPortError::Rejected as R;
        if !owned {
            return Err(R("Sub-thread does not belong to this parent Chat"));
        }
        let prompt = Prompt::new("prompt", args.prompt).map_err(|_| R("Invalid prompt"))?;
        let app = self.app.clone();
        let project_id = self.owner.project_id.clone();
        let child_id = args.subthread_id.clone();
        tauri::async_runtime::spawn(async move {
            let state = app.state::<AppState>();
            let _ = send_child_followup(&state, project_id, &child_id, prompt).await;
        });
        let list = self.list_subthreads()?;
        list.into_iter()
            .find(|item| item.child_chat_id == args.subthread_id)
            .ok_or(R("Sub-thread not found"))
    }

    fn list_subthreads(&self) -> Result<Vec<DelegatedSubthreadSummary>, DelegationPortError> {
        let state = self.app.state::<AppState>();
        list_delegated_subthreads(
            &state.database,
            self.owner.project_id.as_str(),
            Some(self.owner.chat_id.as_str()),
        )
        .map_err(port_err)
    }

    fn read_subthread(
        &self,
        subthread_id: &str,
    ) -> Result<DelegatedSubthreadRead, DelegationPortError> {
        let state = self.app.state::<AppState>();
        let artifacts = state
            .database
            .artifacts()
            .list_artifacts(self.owner.project_id.as_str(), subthread_id)
            .map(|items| items.into_iter().map(|a| a.title).collect())
            .unwrap_or_default();
        read_delegated_subthread(
            &state.database,
            self.owner.project_id.as_str(),
            self.owner.chat_id.as_str(),
            subthread_id,
            artifacts,
        )
        .map_err(port_err)
    }

    fn wait_subthread(
        &self,
        args: WaitArgs,
    ) -> Result<Vec<DelegatedSubthreadSummary>, DelegationPortError> {
        let secs = args.timeout_secs.unwrap_or(15).clamp(1, 30);
        let wait_all = args.wait_for.as_deref() == Some("all");
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            let mut items = self.list_subthreads()?;
            if let Some(filter) = &args.subthread_ids {
                items.retain(|i| filter.iter().any(|id| id == &i.child_chat_id));
            }
            let settled = |item: &DelegatedSubthreadSummary| {
                item.status != "working" || item.needs_approval || item.needs_input
            };
            let done = if items.is_empty() {
                true
            } else if wait_all {
                items.iter().all(settled)
            } else {
                items.iter().any(settled)
            };
            if done || Instant::now() >= deadline {
                return Ok(items);
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    fn cancel_subthread(
        &self,
        subthread_id: &str,
    ) -> Result<DelegatedSubthreadSummary, DelegationPortError> {
        let state = self.app.state::<AppState>();
        let owned = verify_parent_owns_child(
            &state.database,
            self.owner.project_id.as_str(),
            self.owner.chat_id.as_str(),
            subthread_id,
        )
        .map_err(port_err)?;
        use DelegationPortError::Rejected as R;
        if !owned {
            return Err(R("Sub-thread does not belong to this parent Chat"));
        }
        cancel_child_chat_inner(&state, self.owner.project_id.as_str(), subthread_id);
        self.emit_changed(self.owner.chat_id.as_str(), subthread_id);
        let list = self.list_subthreads()?;
        list.into_iter()
            .find(|item| item.child_chat_id == subthread_id)
            .ok_or(R("Sub-thread not found"))
    }
}

pub(crate) fn attach_agents_mcp(
    app: &tauri::AppHandle,
    database: &sage_db::database::Database,
    owner: &RuntimeOwner,
    admission: &mut McpAdmission,
) -> Option<sage_acp_service::McpListenerGuard> {
    if chat_delegation_depth(database, owner.project_id.as_str(), owner.chat_id.as_str())
        >= MAX_DELEGATION_DEPTH
    {
        return None;
    }
    let executable = std::env::current_exe().ok()?;
    let command = executable.to_str()?.to_owned();
    let host = AgentsMcpTcpHost::bind().ok()?;
    let env: Vec<McpEnv> = host
        .child_env()
        .into_iter()
        .map(|(name, value)| McpEnv::new(name, value))
        .collect();
    let descriptor = McpServerDescriptor::Stdio {
        name: AGENTS_MCP_SERVER_NAME.to_owned(),
        command,
        args: vec![AGENTS_MCP_BRIDGE_ARG.to_owned()],
        env,
    };
    if admission.push_server(descriptor).is_err() {
        return None;
    }
    let port = Arc::new(ServiceAgentsPort::new(app.clone(), owner.clone()));
    let server = Arc::new(AgentsMcpServer::new(port));
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    let db = database.clone();
    let check_owner = owner.clone();
    let _ = std::thread::Builder::new()
        .name("sage-agents-mcp-host".into())
        .spawn(move || {
            let last_live = std::cell::Cell::new(None::<std::time::Instant>);
            host.serve(server, stop_bg, move || {
                if last_live
                    .get()
                    .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(1))
                {
                    return true;
                }
                let live = sage_acp_store::session_is_live(
                    &db,
                    check_owner.project_id.as_str(),
                    check_owner.chat_id.as_str(),
                    check_owner.session_id.as_str(),
                )
                .unwrap_or(false);
                if live {
                    last_live.set(Some(std::time::Instant::now()));
                } else {
                    last_live.set(None);
                }
                live
            });
        });
    Some(sage_acp_service::McpListenerGuard::new(stop))
}
