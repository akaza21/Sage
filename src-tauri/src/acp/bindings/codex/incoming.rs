use serde_json::{Map, Value};

use sage_acp_protocol::{
    contract::RequiredText,
    intent::{NormalizedPayload, SafeResourceRef, UnavailableResourceReason},
    lifecycle::{ItemLifecycle, ToolState, TurnState},
};
use sage_core::limits::LIMITS;

use super::{
    request::RequestKind,
    state::{CodexAdapter, ScopedExternalId},
};

pub(super) mod support;
use support::{capability, error_payload, identity, text};
pub(in crate::acp::bindings::codex) use support::{
    command_output_token, sanitize_hiding_paths, validate_shape,
};

mod items;
use items::{normalize_item, normalize_materialized_command};

type NormalizedItemParts = (NormalizedPayload, Option<ToolState>, Option<ItemLifecycle>);

pub(crate) fn normalize_transcript_item<M: ResourceMapper>(
    item: &Map<String, Value>,
    lifecycle: ItemLifecycle,
    mapper: &M,
) -> Result<Option<NormalizedItemParts>, IngressError> {
    normalize_item(item, lifecycle, mapper)
}

mod requests;
use requests::server_request;

mod error_info;
pub(crate) use error_info::FailureReason;
mod dense;
mod notifications;
use notifications::notification;

mod response;
use response::{browser_mcp_unavailable, response};

pub(super) mod rate_limits;

mod background_terminals;

mod model_catalog;
use model_catalog::parse_models;
pub(in crate::acp::bindings::codex) use model_catalog::parse_reasoning_efforts;

pub(crate) trait ResourceMapper {
    fn map_existing(
        &self,
        absolute_path: &str,
    ) -> Result<SafeResourceRef, UnavailableResourceReason>;

    fn map_missing_display(&self, _absolute_path: &str) -> Option<SafeResourceRef> {
        None
    }

    fn read_diff_context(&self, _resource: &SafeResourceRef) -> Option<String> {
        None
    }
}

pub(in crate::acp::bindings::codex) const UNPROJECTED_DIAGNOSTIC: &str =
    "Codex emitted a message Sage does not project";

pub(in crate::acp::bindings::codex) fn record_unprojected(method: &str) {
    if reports_diagnostics() {
        tracing::warn!(codex_method = %sanitize_hiding_paths(method), "{UNPROJECTED_DIAGNOSTIC}");
    }
}

thread_local! {
    static TRIAL_READ: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `read` as a trial read of native frames: the diagnostics ingestion
/// would report stay unreported, because only the real read reports them.
pub(in crate::acp::bindings::codex) fn trial_read<T>(read: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            TRIAL_READ.with(|trial| trial.set(self.0));
        }
    }
    let _restore = Restore(TRIAL_READ.with(|trial| trial.replace(true)));
    read()
}

pub(in crate::acp::bindings::codex) fn reports_diagnostics() -> bool {
    !TRIAL_READ.with(std::cell::Cell::get)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModelDescriptor {
    pub(crate) id: RequiredText<512>,
    pub(crate) name: RequiredText<512>,
    pub(crate) is_default: bool,
    pub(crate) supported_efforts: Vec<ReasoningEffort>,
    pub(crate) default_effort: Option<RequiredText<512>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReasoningEffort {
    pub(crate) id: RequiredText<512>,
    pub(crate) description: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DenyResponse {
    pub(crate) external_request: ScopedExternalId,
    pub(crate) bytes: Vec<u8>,
}

pub(crate) use crate::acp::bindings::adapter::ItemUpdateMode;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum IncomingEvent {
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
    /// Sent before the failed Turn it explains.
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
pub(crate) enum IngressDisposition {
    Events(Vec<IncomingEvent>),
    IgnoredLate,
    /// Codex started a Turn on its own; the session identity announces it.
    HarnessTurnStarted(ScopedExternalId),
    /// Raw reasoning text: validated for identity and deliberately never
    /// projected.
    DroppedRawReasoning,
    GoalMutationRejected,
    GoalMutationApplied,
    Controlled(crate::acp::goal::NativeRpcReply),
    UsageUpdated(rate_limits::RateLimitBucket),
    /// The answer to a usage read; `None` when nothing usable was reported.
    UsageRead(Option<rate_limits::RateLimits>),
    UsageRefused,
    /// The account signed in to ChatGPT, so usage may be reported again.
    UsageReset,
    /// The answer to a background-terminal request; `None` when Codex
    /// refused it or answered outside the pinned shape.
    Terminals(Option<crate::acp::goal::NativeRpcReply>),
    SettingsUpdated {
        model: sage_acp_protocol::intent::ModelId,
        effort: Option<RequiredText<512>>,
    },
    DuplicateTerminal,
    DuplicateServerRequest {
        denial: Option<Vec<u8>>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum IngressError {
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
}

pub(in crate::acp::bindings::codex) fn ingress_error_note(error: IngressError) -> &'static str {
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
    }
}

pub(crate) fn ingest<M: ResourceMapper>(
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

pub(crate) fn ingest_with_declarations<M: ResourceMapper>(
    adapter: &mut CodexAdapter,
    bytes: &[u8],
    mapper: &M,
    declarations: &sage_acp_protocol::declared_test::DeclaredTestCommands,
) -> Result<IngressDisposition, IngressError> {
    ingest_inner(adapter, bytes, mapper, declarations)
}

pub(crate) fn ingest_dense_value<M: ResourceMapper>(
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
        Some(Ok(dense::DenseOutcome::Ingest)) => {
            validate_shape(&value)?;
            ingest_parsed_value(adapter, value, mapper, declarations)
        }
        Some(Err(error)) => Err(error),
        None => Err(IngressError::Malformed),
    }
}

fn ingest_inner<M: ResourceMapper>(
    adapter: &mut CodexAdapter,
    bytes: &[u8],
    mapper: &M,
    declarations: &sage_acp_protocol::declared_test::DeclaredTestCommands,
) -> Result<IngressDisposition, IngressError> {
    if bytes.len() > LIMITS.wire.frame_bytes as usize {
        return Err(IngressError::FrameBytes);
    }
    let mut value: Value = serde_json::from_slice(bytes).map_err(|_| IngressError::Malformed)?;
    if let Err(err) = validate_shape(&value).or_else(|_| {
        support::validate_shape_with_catalog(&value, adapter.command_catalog_path(bytes))
    }) {
        match dense::compact_dense_notification(&mut value, adapter) {
            Some(Ok(dense::DenseOutcome::IgnoreUnprojected)) => {
                return Ok(IngressDisposition::IgnoredLate);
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

fn ingest_parsed_value<M: ResourceMapper>(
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
    let params = object
        .get("params")
        .and_then(Value::as_object)
        .ok_or(IngressError::Malformed)?;
    if object.contains_key("id") {
        return server_request(adapter, object, method, params);
    }
    let thread = params.get("threadId").and_then(Value::as_str).or_else(|| {
        (method == "thread/started")
            .then(|| params.get("thread")?.get("id")?.as_str())
            .flatten()
    });
    if thread.is_some_and(|thread| adapter.is_bound_child_thread(thread))
        && matches!(method, "item/started" | "item/completed" | "turn/completed")
    {
        return if method == "turn/completed" {
            notifications::child_turn_completed(adapter, params)
        } else {
            notifications::child_item_event(adapter, params, method, mapper)
        };
    }
    if thread.is_some_and(|thread| adapter.ignore_unbound_thread_notification(thread)) {
        return Ok(IngressDisposition::IgnoredLate);
    }
    notification(adapter, method, params, mapper, declarations)
}
