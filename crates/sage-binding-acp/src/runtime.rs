pub(super) mod auth;
mod commands;
mod config;
mod config_parse;
pub(crate) mod dense;
mod elicitation;
mod factory;
mod ids;
mod ingress;
mod launch;
mod permission_commands;
mod session_list;
mod session_ops;
mod steer;
mod title_read;
mod turn;
pub use factory::{StandardAcpBindingSource, StandardAcpRuntimeFactory};
use ids::response_id;
pub(super) use ids::scoped_permission_id;
pub(super) use session_list::parse_rfc3339_seconds;

use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use serde_json::{Value, json};

use sage_acp_core::{
    AdapterBatch, AdapterEgress, AdapterEvent, AdapterRuntimeError, EgressToken, McpAdmission,
    MessageFields, OrAdapterError, OutboundFrame, RefusalDetail,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{RequiredText, RuntimeEpoch, SageAgentSessionId},
    intent::{CapabilitySnapshotV1, ExternalId, ModelId},
    session_config::{ConfigId, ConfigValue, SessionConfig},
};
use sage_project::ProjectRootAuthority;

use super::{
    StandardAcpHandshake, StandardAcpProfile,
    handshake::request_frame,
    translator::{StandardAcpTranslator, StreamCoalescer, TranslationError},
};

const MAX_PENDING_REQUESTS: usize = 16;

pub(super) struct StandardAcpRuntime {
    profile: &'static StandardAcpProfile,
    source: Arc<dyn StandardAcpBindingSource>,
    binding_digest: [u8; 32],
    runtime_epoch: RuntimeEpoch,
    session_id: SageAgentSessionId,
    project_root: Option<ProjectRootAuthority>,
    additional_project_roots: Vec<ProjectRootAuthority>,
    workspace_root: PathBuf,
    workspace_identity: [u8; 24],
    additional_roots: Vec<PathBuf>,
    supports_additional_directories: bool,
    handshake: StandardAcpHandshake,
    next_request_id: u64,
    pending: BTreeMap<u64, PendingRequest>,
    capabilities: Option<CapabilitySnapshotV1>,
    active: Option<ActiveSession>,
    close_pending: bool,
    delivery_unknown: Option<u64>,
    current_mode_id: Option<String>,
    available_modes: Vec<String>,
    session_config: Option<SessionConfig>,
    config_pending: bool,
    config_hydrating: bool,
    pending_initial_model: Option<ModelId>,
    pending_native_read: Option<session_list::PendingNativeRead>,
    native_rpc_reply: Option<sage_acp_core::NativeRpcReply>,
    pending_prompt: Option<DeferredPrompt>,
    permissions: BTreeMap<String, PermissionIntent>,
    elicitations: BTreeMap<String, elicitation::ElicitationIntent>,
    sign_in: auth::SignIn,
    refusal_detail: Option<RefusalDetail>,
    deferred: Vec<super::translator::AdapterEvent>,
    loading_commands: std::sync::Arc<sage_acp_core::CommandState>,
    safety_alerted: bool,
    title_read: Option<title_read::TitleRead>,
    usage_cell: Option<Arc<sage_acp_protocol::usage::UsageCell>>,
    artifact_capability: Option<Arc<dyn sage_acp_core::ArtifactCapability>>,
    has_artifacts_mcp: bool,
    full_access: bool,
    own_files_root: Option<PathBuf>,
    artifact_stream: sage_acp_core::ArtifactStreamTracker,
    held: sage_acp_core::HeldOutput,
}

struct ActiveSession {
    commands: std::sync::Arc<sage_acp_core::CommandState>,
    external_id: ExternalId,
    translator: StandardAcpTranslator,
    coalescer: StreamCoalescer,
    turn: Option<TurnIntent>,
}

struct TurnIntent {
    external_id: ExternalId,
    client_message_id: RequiredText<512>,
    request_id: u64,
    access_mode: SessionAccessMode,
    prompt_written: bool,
    cancel_deferred: bool,
    tool_paths: BTreeMap<String, std::collections::BTreeSet<String>>,
    plan_file: Option<PathBuf>,
}

struct DeferredPrompt {
    prompt: sage_acp_core::Prompt,
    client_message_id: RequiredText<512>,
    mode_id: String,
    request_id: u64,
    cancelled: bool,
    access_mode: SessionAccessMode,
}

struct PermissionIntent {
    translator_id: String,
    tool_id: String,
    request_digest: [u8; 32],
    wire_id: Value,
    allow_once_option_id: Option<String>,
    allow_always_option_id: Option<String>,
    reply: PermissionReply,
    state: PermissionState,
    turn_request_id: u64,
    approved_path: Option<PathBuf>,
    client_write_used: bool,
    created_file_content: Option<String>,
    created_file_written: bool,
}

impl PermissionIntent {
    fn allowed(&self) -> bool {
        matches!(
            self.reply,
            PermissionReply::AllowOnce | PermissionReply::AllowAlways
        )
    }

    fn allow_written(&self) -> bool {
        self.allowed() && self.state == PermissionState::Written
    }

    fn option_id(&self, reply: PermissionReply) -> Option<&str> {
        match reply {
            PermissionReply::AllowAlways => self.allow_always_option_id.as_deref(),
            _ => self.allow_once_option_id.as_deref(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PermissionReply {
    Deny,
    AllowOnce,
    AllowAlways,
    AwaitUser,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PermissionState {
    Pending,
    Committed,
    Queued,
    Written,
}

enum PendingRequest {
    Initialize,
    OpenSession {
        expected_id: Option<ExternalId>,
        loaded: bool,
    },
    InitialModel {
        external_id: ExternalId,
        loaded: bool,
        model_id: ModelId,
    },
    Authenticate,
    Prompt,
    Steer,
    SetMode,
    SetConfigOption {
        config_id: String,
        value: ConfigValue,
    },
    SetConfigMode {
        mode_id: ConfigId,
    },
    CloseSession,
}

impl StandardAcpRuntime {
    pub(super) fn new(
        profile: &'static StandardAcpProfile,
        source: Arc<dyn StandardAcpBindingSource>,
        binding_digest: [u8; 32],
        runtime_epoch: RuntimeEpoch,
        session_id: SageAgentSessionId,
        roots: (ProjectRootAuthority, Vec<ProjectRootAuthority>),
        mcp: McpAdmission,
    ) -> Self {
        let (project_root, additional_project_roots) = roots;
        let additional_roots = additional_project_roots
            .iter()
            .take(sage_acp_core::MAX_ADDITIONAL_DIRS)
            .map(|root| root.as_path().to_path_buf())
            .collect();
        let usage_cell = source.usage_cell();
        let artifact_capability = mcp.artifact_capability().cloned();
        let has_artifacts_mcp = artifact_capability.is_some()
            || mcp.wire().iter().any(|server| {
                server.text("name") == Some(sage_acp_core::ARTIFACTS_MCP_SERVER_NAME)
            });
        Self {
            profile,
            source,
            binding_digest,
            runtime_epoch,
            session_id,
            workspace_root: project_root.as_path().to_path_buf(),
            workspace_identity: project_root.identity_bytes(),
            additional_roots,
            additional_project_roots,
            supports_additional_directories: false,
            project_root: Some(project_root),
            handshake: StandardAcpHandshake::with_mcp(profile, mcp),
            next_request_id: 0,
            pending: BTreeMap::new(),
            capabilities: None,
            active: None,
            close_pending: false,
            delivery_unknown: None,
            current_mode_id: None,
            available_modes: Vec::new(),
            session_config: None,
            config_pending: false,
            config_hydrating: false,
            pending_initial_model: None,
            pending_native_read: None,
            native_rpc_reply: None,
            pending_prompt: None,
            permissions: BTreeMap::new(),
            elicitations: BTreeMap::new(),
            sign_in: auth::SignIn::default(),
            refusal_detail: None,
            deferred: Vec::new(),
            loading_commands: std::sync::Arc::default(),
            safety_alerted: false,
            title_read: None,
            usage_cell,
            artifact_capability,
            has_artifacts_mcp,
            full_access: false,
            own_files_root: None,
            artifact_stream: sage_acp_core::ArtifactStreamTracker::default(),
            held: sage_acp_core::HeldOutput::default(),
        }
    }

    pub(super) fn with_full_access(mut self, full_access: bool) -> Self {
        self.full_access = full_access && self.profile.full_access_arg.is_some();
        self
    }

    pub(super) fn with_agent_home(mut self, home: Option<PathBuf>) -> Self {
        self.own_files_root = home
            .zip(self.profile.own_files_dir)
            .map(|(home, folder)| home.join(folder));
        self
    }

    fn next_id(&self) -> u64 {
        self.next_request_id.saturating_add(1)
    }

    fn request(
        &mut self,
        pending: PendingRequest,
        method: &str,
        params: Value,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.reserve(pending, request_frame(self.next_id(), method, params))
    }

    fn reserve(
        &mut self,
        pending: PendingRequest,
        value: Value,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.delivery_unknown.is_some() || self.pending.len() >= MAX_PENDING_REQUESTS {
            return Err(AdapterRuntimeError::Operation);
        }
        let id = response_id(&value)?;
        if id != self.next_id() {
            return Err(AdapterRuntimeError::Operation);
        }
        let frame = outbound(value)?;
        self.pending.insert(id, pending);
        self.next_request_id = id;
        Ok(AdapterEgress::new(frame, EgressToken::request(id)))
    }

    fn require(
        &self,
        offered: impl FnOnce(&CapabilitySnapshotV1) -> bool,
    ) -> Result<(), AdapterRuntimeError> {
        self.capabilities
            .as_ref()
            .is_some_and(offered)
            .then_some(())
            .ok_or(AdapterRuntimeError::UnsupportedCommand)
    }

    fn turn(&self) -> Option<&TurnIntent> {
        self.active.as_ref()?.turn.as_ref()
    }

    fn turn_mut(&mut self) -> Option<&mut TurnIntent> {
        self.active.as_mut()?.turn.as_mut()
    }

    fn initialize(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.capabilities.is_some() {
            return Err(AdapterRuntimeError::Operation);
        }
        let value = self.handshake.initialize().or_operation()?;
        self.reserve(PendingRequest::Initialize, value)
    }

    fn turn_external_id(&self, kind: &str, id: u64) -> Result<ExternalId, AdapterRuntimeError> {
        ExternalId::new(
            "externalTurnId",
            format!("{}-{kind}-{id}", self.profile.harness_id),
        )
        .or_frame()
    }
}

fn permission_identity(
    value: Option<&Value>,
) -> Result<(String, String, Value), AdapterRuntimeError> {
    let (kind, id, wire) = match value {
        Some(Value::String(value)) if !value.is_empty() && value.len() <= 512 => {
            ("string", value.clone(), Value::String(value.clone()))
        }
        Some(Value::Number(value)) => {
            let id = value
                .as_u64()
                .filter(|id| *id <= i64::MAX as u64)
                .or_frame()?;
            ("number", id.to_string(), Value::Number(value.clone()))
        }
        _ => return Err(AdapterRuntimeError::Frame),
    };
    let token = format!("{kind}:{id}");
    Ok((token, id, wire))
}

fn answer(
    wire_id: &Value,
    outcome: Result<Value, (i32, &str)>,
    token: EgressToken,
) -> Result<AdapterEgress, AdapterRuntimeError> {
    let (key, body) = match outcome {
        Ok(result) => ("result", result),
        Err((code, message)) => ("error", json!({"code": code, "message": message})),
    };
    let frame = outbound(json!({"jsonrpc": "2.0", "id": wire_id, key: body}))?;
    Ok(AdapterEgress::new(frame, token))
}

fn sending(egress: AdapterEgress) -> Result<AdapterBatch, AdapterRuntimeError> {
    AdapterBatch::new(Vec::new(), vec![egress])
}

fn telling(event: AdapterEvent) -> Result<AdapterBatch, AdapterRuntimeError> {
    AdapterBatch::new(vec![event], Vec::new())
}

fn outbound(value: Value) -> Result<OutboundFrame, AdapterRuntimeError> {
    serde_json::to_vec(&value)
        .or_frame()
        .and_then(|bytes| OutboundFrame::new(bytes).or_frame())
}

#[cfg(test)]
mod tests;

pub(super) fn map_translation(error: TranslationError) -> AdapterRuntimeError {
    match error {
        TranslationError::EventLimit
        | TranslationError::ToolLimit
        | TranslationError::ItemLimit
        | TranslationError::PermissionLimit => AdapterRuntimeError::BatchCount,
        TranslationError::PlanLimit => AdapterRuntimeError::BatchBytes,
        _ => AdapterRuntimeError::Frame,
    }
}
