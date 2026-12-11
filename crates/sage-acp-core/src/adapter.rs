use crate::prompt::Prompt;
use crate::{
    host::ActivityRole,
    transport::{Frame, OutboundFrame},
};
use sage_acp_protocol::{
    contract::{RequiredText, RuntimeEpoch, SageAgentSessionId, SageServerRequestId},
    intent::{
        ActivityProvenanceV1, CapabilitySnapshotV1, ExternalId, ModelId, NormalizedPayload,
        PageCursor, SafeResourceRef, UnavailableResourceReason, session_event::SessionScopedEvent,
    },
    lifecycle::{ActivityLifecycle, ItemLifecycle, ToolState, TurnState, TurnTerminalReason},
};
use sage_core::limits::LIMITS;

mod dense_compact;
pub use dense_compact::{CompactReport, DenseSchema, compact_dense_frame, compact_dense_value};
mod dense_preview;
pub use dense_preview::{TRUNCATED_PAYLOAD_SUFFIX, write_bounded_json_preview};
mod egress_resolution;
mod egress_token;
pub use egress_token::{EgressToken, HarnessReplyKind};
mod invalid_response;
pub use invalid_response::{catalog_response_id, response_id_for_discard};
mod model;
pub use model::{
    AdapterIdentity, AdapterModel, AdapterOptionalEgress, AdapterRuntimeError, HarnessAdapter,
    HarnessTurnAuthority, OversizedResponseOutcome,
};
mod safe_reply;
mod tool_ledger;
pub use tool_ledger::{TOOL_LEDGER_TOMBSTONE_CAPACITY, ToolInsertOutcome, ToolLedger, ToolLookup};

/// Native-only command input. This type deliberately has no `Debug` or
/// serialization implementation because it can contain a canonical absolute
/// path or prompt text.
pub enum AdapterCommand {
    Initialize,
    ModelPage {
        cursor: Option<PageCursor>,
    },
    NewSession {
        native_root: String,
        model: Option<ModelId>,
    },
    ResumeSession {
        external_session_id: ExternalId,
        native_root: String,
        model: Option<ModelId>,
    },
    LoadSession {
        external_session_id: ExternalId,
    },
    CloseSession,
    Prompt {
        prompt: Prompt,
        client_message_id: RequiredText<512>,
        access_mode: sage_acp_protocol::access_mode::SessionAccessMode,
    },
    Steer {
        prompt: Prompt,
        client_message_id: RequiredText<512>,
    },
    Cancel,
    ResolvePermission {
        request_id: SageServerRequestId,
        decision: sage_acp_protocol::permissions::PermissionDecision,
    },
}

/// The one resource-mapping seam shared by every harness binding. The absolute
/// native path is transient and must not be retained in errors, events,
/// SQLite, or WebView projections.
pub trait ResourceMapper {
    fn map_existing(
        &self,
        absolute_path: &str,
    ) -> Result<SafeResourceRef, UnavailableResourceReason>;

    fn map_missing_display(&self, _absolute_path: &str) -> Option<SafeResourceRef> {
        None
    }

    /// Callers must validate the patch against it before retaining a snapshot.
    fn read_diff_context(&self, _resource: &SafeResourceRef) -> Option<String> {
        None
    }

    /// An owned handle that hashes the file's bytes off the caller's thread.
    /// Agent writes are recorded with it.
    fn content_probe(
        &self,
        _resource: &SafeResourceRef,
    ) -> Option<crate::resource_mapper::ContentProbe> {
        None
    }

    /// Pre-validated native workspace root paths used purely for zero-I/O
    /// lexical prefix stripping in command summaries.
    fn lexical_roots(&self) -> Vec<&std::path::Path> {
        Vec::new()
    }
}

pub struct NoResources;

impl ResourceMapper for NoResources {
    fn map_existing(
        &self,
        _absolute_path: &str,
    ) -> Result<SafeResourceRef, UnavailableResourceReason> {
        Err(UnavailableResourceReason::Foreign)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AdapterActivityItem {
    pub activity_id: AdapterIdentity,
    pub item_id: AdapterIdentity,
    pub parent_activity_id: Option<AdapterIdentity>,
    pub parent_item_id: AdapterIdentity,
    pub activity_kind: RequiredText<128>,
    pub role: ActivityRole,
    pub activity_lifecycle: ActivityLifecycle,
    pub depth: u8,
    pub observed_sequence: u64,
    pub provenance: ActivityProvenanceV1,
    pub item_lifecycle: ItemLifecycle,
    pub item_tool_state: Option<ToolState>,
    pub payload: NormalizedPayload,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum ItemUpdateMode {
    Append,
    Replace,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub enum AdapterEvent {
    Initialized {
        capabilities: CapabilitySnapshotV1,
    },
    SessionReady {
        id: AdapterIdentity,
        loaded: bool,
    },
    Models {
        models: Vec<AdapterModel>,
        next_cursor: Option<PageCursor>,
    },
    Turn {
        id: AdapterIdentity,
        state: TurnState,
    },
    /// The harness began a Turn on its own, with none open. `id` is the
    /// exact session identity. The adapter holds what that Turn reported
    /// until Sage names the Turn with `HarnessAdapter::adopt_turn`.
    TurnStarted {
        id: AdapterIdentity,
    },
    TerminalReason {
        id: AdapterIdentity,
        reason: TurnTerminalReason,
        message: Option<sage_acp_protocol::contract::SafeText<8192>>,
        /// What the user can do about it, in Sage's fixed words.
        remediation: Option<&'static str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        resets_at_ms: Option<i64>,
    },
    Item {
        id: AdapterIdentity,
        lifecycle: ItemLifecycle,
        tool_state: Option<ToolState>,
        payload: NormalizedPayload,
    },
    ChildThreadItem {
        id: AdapterIdentity,
        lifecycle: ItemLifecycle,
        payload: NormalizedPayload,
        child_thread_id: ExternalId,
    },
    ChildLiveItem {
        child_thread_id: ExternalId,
        child_turn_id: ExternalId,
        item_id: ExternalId,
        role: Option<sage_acp_protocol::codex_protocol::ChildTextRole>,
        lifecycle: ItemLifecycle,
        tool_state: Option<ToolState>,
        payload: NormalizedPayload,
    },
    ChildTurnStatus {
        child_thread_id: ExternalId,
        child_turn_id: ExternalId,
        status: TurnState,
    },
    FilePair {
        id: AdapterIdentity,
        external_item_id: ExternalId,
        old_text: String,
        new_text: String,
    },
    ActivityItem(Box<AdapterActivityItem>),
    Usage {
        turn_id: AdapterIdentity,
        payload: NormalizedPayload,
    },
    TurnSpend {
        turn_id: AdapterIdentity,
        input_tokens: u64,
        output_tokens: u64,
        cache_read_tokens: u64,
        cache_write_tokens: u64,
        cost_micros: Option<u64>,
        model_id: Option<String>,
        provider_id: Option<String>,
    },
    /// A fact about the session rather than one Turn: a notice, the harness
    /// title, the effective model, or long-lived activity. `id` is the exact
    /// session identity; it is admitted with or without an open Turn.
    Session {
        id: AdapterIdentity,
        event: SessionScopedEvent,
    },
    PermissionRequest {
        turn_id: AdapterIdentity,
        item_id: AdapterIdentity,
        external_request_id: ExternalId,
        payload: NormalizedPayload,
        request_payload_digest: [u8; 32],
    },
    PermissionResolved {
        turn_id: AdapterIdentity,
        external_request_id: ExternalId,
        state: sage_acp_protocol::lifecycle::ServerRequestState,
    },
    Acknowledged,
    SteerResponse {
        request_id: u64,
        accepted: bool,
    },
    Absorbed,
    Unsupported(NormalizedPayload),
    Error(NormalizedPayload),
    IgnoredLate,
    IgnoredDuplicate,
}

pub struct AdapterEgress {
    frame: OutboundFrame,
    token: EgressToken,
}

impl AdapterEgress {
    pub fn new(frame: OutboundFrame, token: EgressToken) -> Self {
        Self { frame, token }
    }

    pub fn frame(&self) -> &OutboundFrame {
        &self.frame
    }

    pub fn token(&self) -> &EgressToken {
        &self.token
    }

    pub fn into_frame(self) -> OutboundFrame {
        self.frame
    }

    pub fn into_token(self) -> EgressToken {
        self.token
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EgressResolution {
    QueueRejected,
    Queued,
    WriteZeroBytes,
    Written,
    DeliveryUnknown,
}

pub struct AdapterBatch {
    events: Vec<AdapterEvent>,
    egress: Vec<AdapterEgress>,
    actual_bytes: usize,
}

#[derive(Default)]
pub struct AdapterBatchBuilder {
    events: Vec<AdapterEvent>,
    egress: Vec<AdapterEgress>,
    event_bytes: usize,
    control_egress_bytes: usize,
    reply_egress_bytes: usize,
}

mod batch_builder;
pub use batch_builder::BATCH_REPLY_EGRESS_BYTES;
mod held;
pub use held::{HeldOutput, MAX_HELD_ITEMS};

mod refusal_detail;
pub use refusal_detail::RefusalDetail;

pub const PROVISIONAL_TURN_HANDOFF_MILLIS: u64 = 10_000;

mod byte_count;
use byte_count::event_bytes;
pub use byte_count::json_bytes;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_resources_maps_every_path_as_foreign_and_shows_no_missing_display() {
        let mapper: &dyn ResourceMapper = &NoResources;
        for path in [
            "/repo/src/main.rs",
            "",
            r"C:\Users\me\secret.txt",
            "relative/x",
        ] {
            assert_eq!(
                mapper.map_existing(path),
                Err(UnavailableResourceReason::Foreign)
            );
            assert_eq!(mapper.map_missing_display(path), None);
        }
    }
}
