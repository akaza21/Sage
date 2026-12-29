use sage_acp_core::MessageFields;
use serde_json::{Map, Value};

use sage_acp_protocol::{
    contract::RequiredText,
    intent::NormalizedPayload,
    lifecycle::{ItemLifecycle, ToolState, TurnState},
};
use sage_core::limits::LIMITS;

use super::{
    request::RequestKind,
    state::{CodexAdapter, ScopedExternalId},
};

pub(super) mod support;
use support::{capability, error_payload, identity, text};
pub(crate) use support::{command_output_token, sanitize_hiding_paths, validate_shape};

mod items;
use items::{normalize_item, normalize_materialized_command};

type NormalizedItemParts = (NormalizedPayload, Option<ToolState>, Option<ItemLifecycle>);

pub fn normalize_transcript_item<M: ResourceMapper + ?Sized>(
    item: &Map<String, Value>,
    lifecycle: ItemLifecycle,
    mapper: &M,
) -> Result<Option<NormalizedItemParts>, IngressError> {
    normalize_item(item, lifecycle, mapper)
}

mod requests;
use requests::{
    approval_text::files as files_to_approve, server_request, user_input::asked_in_message,
};

mod error_info;
pub use error_info::FailureReason;
mod dense;
mod notifications;
use notifications::notification;

mod response;
pub(crate) use response::INVALID_REQUEST;
use response::{browser_mcp_unavailable, response};

pub(super) mod rate_limits;
pub use rate_limits::{RateLimitBucket, RateLimits};

mod background_terminals;

mod model_catalog;
use model_catalog::parse_models;
pub(crate) use model_catalog::parse_reasoning_efforts;

pub(crate) use sage_acp_core::ResourceMapper;

pub(crate) const UNPROJECTED_DIAGNOSTIC: &str = "Codex emitted a message Sage does not project";

pub(crate) fn record_unprojected(method: &str) {
    if reports_diagnostics() {
        tracing::warn!(codex_method = %sanitize_hiding_paths(method), "{UNPROJECTED_DIAGNOSTIC}");
    }
}

thread_local! {
    static TRIAL_READ: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) fn trial_read<T>(read: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            TRIAL_READ.with(|trial| trial.set(self.0));
        }
    }
    let _restore = Restore(TRIAL_READ.with(|trial| trial.replace(true)));
    read()
}

pub(crate) fn reports_diagnostics() -> bool {
    !TRIAL_READ.with(std::cell::Cell::get)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelDescriptor {
    pub id: RequiredText<512>,
    pub name: RequiredText<512>,
    pub is_default: bool,
    pub supported_efforts: Vec<ReasoningEffort>,
    pub default_effort: Option<RequiredText<512>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReasoningEffort {
    pub id: RequiredText<512>,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DenyResponse {
    pub external_request: ScopedExternalId,
    pub bytes: Vec<u8>,
}

pub(crate) use sage_acp_core::ItemUpdateMode;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IncomingEvent {
    Initialized {
        capabilities: sage_acp_protocol::intent::CapabilitySnapshotV1,
    },
    SessionReady {
        id: ScopedExternalId,
        current_model: Option<RequiredText<512>>,
        current_effort: Option<RequiredText<512>>,
    },
    SessionLoaded {
        id: ScopedExternalId,
    },
    Models {
        models: Vec<ModelDescriptor>,
        next_cursor: Option<RequiredText<512>>,
    },
    Turn {
        id: ScopedExternalId,
        state: TurnState,
    },
    TerminalReason(FailureReason),
    Item {
        id: ScopedExternalId,
        lifecycle: ItemLifecycle,
        tool_state: Option<ToolState>,
        payload: NormalizedPayload,
        update_mode: ItemUpdateMode,
    },
    FilePair {
        id: ScopedExternalId,
        old_text: String,
        new_text: String,
    },
    ChildThreadItem {
        id: ScopedExternalId,
        lifecycle: ItemLifecycle,
        payload: NormalizedPayload,
        child_thread_id: sage_acp_protocol::intent::ExternalId,
    },
    ChildLiveItem {
        child_thread_id: sage_acp_protocol::intent::ExternalId,
        child_turn_id: sage_acp_protocol::intent::ExternalId,
        item_id: sage_acp_protocol::intent::ExternalId,
        role: Option<sage_acp_protocol::codex_protocol::ChildTextRole>,
        lifecycle: ItemLifecycle,
        tool_state: Option<ToolState>,
        payload: NormalizedPayload,
    },
    ChildTurnStatus {
        child_thread_id: sage_acp_protocol::intent::ExternalId,
        child_turn_id: sage_acp_protocol::intent::ExternalId,
        status: TurnState,
    },
    Permission {
        turn_id: ScopedExternalId,
        item_id: ScopedExternalId,
        payload: NormalizedPayload,
        denial: Box<DenyResponse>,
    },
    Usage {
        turn_id: ScopedExternalId,
        payload: NormalizedPayload,
    },
    TurnSpend {
        turn_id: ScopedExternalId,
        spend: sage_acp_protocol::usage::TurnSpendReport,
    },
    Session {
        id: ScopedExternalId,
        event: sage_acp_protocol::intent::session_event::SessionScopedEvent,
    },
    HostToolReply {
        bytes: Vec<u8>,
    },
    PermissionResolved {
        turn_id: ScopedExternalId,
        external_request: ScopedExternalId,
        state: sage_acp_protocol::lifecycle::ServerRequestState,
    },
    Acknowledged {
        closes_session: bool,
    },
    SteerResponse {
        request_id: u64,
        accepted: bool,
    },
    Error(NormalizedPayload),
    McpOauthCompleted,
    McpListRefreshed {
        updated: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IngressDisposition {
    Events(Vec<IncomingEvent>),
    IgnoredLate,
    HarnessTurnStarted(ScopedExternalId),
    DroppedRawReasoning,
    GoalMutationRejected,
    GoalMutationApplied,
    Controlled(sage_acp_core::NativeRpcReply),
    UsageUpdated(rate_limits::RateLimitBucket),
    UsageRead(Option<rate_limits::RateLimits>),
    UsageRefused,
    UsageReset,
    Terminals(Option<sage_acp_core::NativeRpcReply>),
    SettingsUpdated {
        model: sage_acp_protocol::intent::ModelId,
        effort: Option<RequiredText<512>>,
    },
    DuplicateTerminal,
    DuplicateServerRequest {
        denial: Option<Vec<u8>>,
    },
    AutoDeclineServerRequest {
        bytes: Vec<u8>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum IngressError {
    #[error("incoming frame exceeds its byte limit")]
    FrameBytes,
    #[error("incoming JSON is malformed or structurally over limit")]
    Malformed,
    #[error("incoming response is not correlated to an outstanding request")]
    Uncorrelated,
    #[error("incoming message has a conflicting terminal fact")]
    TerminalConflict,
    #[error("incoming message exceeds a normalized collection limit")]
    CollectionLimit,
    #[error("incoming message identity is invalid or foreign")]
    Identity,
    #[error("incoming normalized content is invalid")]
    Content,
    #[error("initialize response lacks the required pinned capability evidence")]
    CapabilityUnavailable,
    #[error("incoming server request is unsupported and requires runtime teardown")]
    UnsupportedServerRequest,
    #[error("permission decline state is conflicting or over limit and requires runtime teardown")]
    PermissionTeardownRequired,
    #[error("Codex took the pending prompt into a Turn running under other access")]
    TurnAccessRefused,
    #[error("Codex reports that sign-in is required")]
    SignInRequired,
    #[error("Codex reports that the requested thread does not exist or has no rollout")]
    SessionNotFound,
}

pub(crate) fn ingress_error_note(error: IngressError) -> &'static str {
    match error {
        IngressError::FrameBytes => "incoming frame exceeded maximum byte limit",
        IngressError::Malformed => "incoming frame failed Codex schema or shape validation",
        IngressError::Uncorrelated => "incoming JSON-RPC response had no matching pending request",
        IngressError::TerminalConflict => "incoming turn terminal conflicted with recorded state",
        IngressError::CollectionLimit => "incoming collection exceeded normalized limit",
        IngressError::Identity => "incoming frame arrived for a foreign or expired identity",
        IngressError::Content => "incoming normalized content failed safety or size contract",
        IngressError::CapabilityUnavailable => {
            "initialize reply omitted required protocol capability"
        }
        IngressError::UnsupportedServerRequest => "harness sent an unsupported server request",
        IngressError::PermissionTeardownRequired => "permission decline state required teardown",
        IngressError::TurnAccessRefused => "harness started a turn under mismatched access mode",
        IngressError::SignInRequired => "harness reported sign-in required on RPC response",
        IngressError::SessionNotFound => "harness reported requested thread not found on resume",
    }
}

pub(crate) fn ingest<M: ResourceMapper + ?Sized>(
    adapter: &mut CodexAdapter,
    bytes: &[u8],
    mapper: &M,
) -> Result<IngressDisposition, IngressError> {
    ingest_inner(
        adapter,
        bytes,
        mapper,
        &sage_acp_protocol::declared_test::DeclaredTestCommands::default(),
    )
}

pub(crate) fn ingest_with_declarations<M: ResourceMapper + ?Sized>(
    adapter: &mut CodexAdapter,
    bytes: &[u8],
    mapper: &M,
    declarations: &sage_acp_protocol::declared_test::DeclaredTestCommands,
) -> Result<IngressDisposition, IngressError> {
    ingest_inner(adapter, bytes, mapper, declarations)
}

pub(crate) fn ingest_dense_value<M: ResourceMapper + ?Sized>(
    adapter: &mut CodexAdapter,
    mut value: Value,
    bytes_len: usize,
    mapper: &M,
    declarations: &sage_acp_protocol::declared_test::DeclaredTestCommands,
) -> Result<IngressDisposition, IngressError> {
    if bytes_len > LIMITS.wire.frame_bytes as usize {
        return Err(IngressError::FrameBytes);
    }
    match dense::compact_dense_notification(&mut value, adapter) {
        Some(Ok(dense::DenseOutcome::IgnoreUnprojected)) => Ok(IngressDisposition::IgnoredLate),
        Some(Ok(dense::DenseOutcome::RefuseRequest(wire_id))) => dense_refusal_disposition(wire_id),
        Some(Ok(dense::DenseOutcome::Ingest)) => {
            validate_shape(&value)?;
            let wire_id = value.get("id").cloned();
            match ingest_parsed_value(adapter, value, mapper, declarations) {
                Ok(disposition) => Ok(disposition),
                Err(_) if wire_id.is_some() => dense_refusal_disposition(wire_id.expect("checked")),
                Err(error) => Err(error),
            }
        }
        Some(Err(error)) => Err(error),
        None => Err(IngressError::Malformed),
    }
}

fn dense_refusal_disposition(wire_id: Value) -> Result<IngressDisposition, IngressError> {
    let bytes = serde_json::to_vec(&serde_json::json!({
        "jsonrpc": "2.0",
        "id": wire_id,
        "error": {"code": -32000, "message": "Dense request refused"}
    }))
    .map_err(|_| IngressError::Malformed)?;
    Ok(IngressDisposition::AutoDeclineServerRequest { bytes })
}

fn ingest_inner<M: ResourceMapper + ?Sized>(
    adapter: &mut CodexAdapter,
    bytes: &[u8],
    mapper: &M,
    declarations: &sage_acp_protocol::declared_test::DeclaredTestCommands,
) -> Result<IngressDisposition, IngressError> {
    let mut value: Value = serde_json::from_slice(bytes).map_err(|_| IngressError::Malformed)?;
    if value["method"] == "item/fileChange/patchUpdated"
        && let Some(params) = value["params"].as_object()
        && let Some((thread, item)) = params.text("threadId").zip(params.text("itemId"))
    {
        adapter.note_files_awaiting_approval(thread, item, None);
    }
    if let Err(err) = validate_shape(&value).or_else(|_| {
        support::validate_shape_with_catalog(&value, adapter.command_catalog_path(bytes))
    }) {
        match dense::compact_dense_notification(&mut value, adapter) {
            Some(Ok(dense::DenseOutcome::IgnoreUnprojected)) => {
                return Ok(IngressDisposition::IgnoredLate);
            }
            Some(Ok(dense::DenseOutcome::RefuseRequest(wire_id))) => {
                return dense_refusal_disposition(wire_id);
            }
            Some(Ok(dense::DenseOutcome::Ingest)) => {
                validate_shape(&value)?;
            }
            Some(Err(compaction_err)) => return Err(compaction_err),
            None => return Err(err),
        }
    }
    ingest_parsed_value(adapter, value, mapper, declarations)
}

fn ingest_parsed_value<M: ResourceMapper + ?Sized>(
    adapter: &mut CodexAdapter,
    value: Value,
    mapper: &M,
    declarations: &sage_acp_protocol::declared_test::DeclaredTestCommands,
) -> Result<IngressDisposition, IngressError> {
    if adapter.provisional_expired() {
        return Err(IngressError::Identity);
    }
    let object = value.as_object().ok_or(IngressError::Malformed)?;
    if object.contains_key("result") || object.contains_key("error") {
        return response(adapter, object, mapper);
    }
    let method = text(object, "method", LIMITS.wire.method_bytes as usize)?;
    let params = object.object("params").ok_or(IngressError::Malformed)?;
    if object.contains_key("id") {
        return server_request(adapter, object, method, params, &mapper.lexical_roots());
    }
    let thread = params.text("threadId").or_else(|| {
        (method == "thread/started")
            .then(|| params.get("thread")?.get("id")?.as_str())
            .flatten()
    });
    if matches!(method, "item/started" | "item/completed")
        && thread.is_some_and(|thread| adapter.asks_from_helper(thread))
    {
        notifications::note_child_files_to_approve(adapter, params, method, mapper);
    }
    if thread.is_some_and(|thread| adapter.is_bound_child_thread(thread))
        && matches!(method, "item/started" | "item/completed" | "turn/completed")
    {
        return if method == "turn/completed" {
            notifications::child_turn_completed(adapter, params)
        } else {
            notifications::child_item_event(adapter, params, method, mapper)
        };
    }
    if method != "serverRequest/resolved"
        && thread.is_some_and(|thread| adapter.ignore_unbound_thread_notification(thread))
    {
        return Ok(IngressDisposition::IgnoredLate);
    }
    match notification(adapter, method, params, mapper, declarations) {
        Err(IngressError::Identity)
            if thread.is_some_and(|thread| adapter.expect_thread(thread).is_ok())
                && support::turn_of(params).is_some_and(|turn| adapter.turn_is_over(turn)) =>
        {
            Ok(IngressDisposition::IgnoredLate)
        }
        ingested => ingested,
    }
}
