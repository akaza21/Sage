use crate::{manifest::Platform, request::RequestError};
use sage_acp_protocol::contract::ContractError;

pub(super) fn observed_platform() -> Platform {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        Platform::MacosAarch64
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        Platform::MacosX86_64
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        Platform::LinuxX86_64
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Platform::WindowsX86_64
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AdapterError {
    #[error(transparent)]
    Request(#[from] RequestError),
    #[error(transparent)]
    Contract(#[from] sage_acp_protocol::contract::ContractError),
    #[error(transparent)]
    Ingress(#[from] IngressError),
    #[error("outstanding request ledger is full")]
    PendingFull,
    #[error("duplicate outstanding request id")]
    DuplicateRequestId,
    #[error("binding capabilities are unavailable or do not admit this operation")]
    CapabilityUnavailable,
    #[error("the adapter was already initialized")]
    AlreadyInitialized,
    #[error("session identity is unavailable")]
    SessionUnavailable,
    #[error("a Turn start is already pending or active")]
    TurnAlreadyActive,
    #[error("active turn identity is unavailable")]
    TurnUnavailable,
    #[error("outbound request does not belong to this adapter")]
    ForeignRequest,
    #[error("external identity conflicts with durable binding")]
    IdentityConflict,
    #[error("external identity belongs to a foreign session, Turn, or epoch")]
    ForeignIdentity,
    #[error("Turn start intent is stale or conflicting")]
    TurnIntentConflict,
    #[error("terminal item ledger is full")]
    TerminalLedgerFull,
    #[error("permission decline lifecycle failed; runtime teardown is required")]
    PermissionTeardownRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TurnStartedRejection {
    ForeignThread,
    OverlappingTurn,
    MissingCorrelation,
    Other,
}

impl TurnStartedRejection {
    pub(crate) fn from_adapter_error(error: &AdapterError) -> Self {
        match error {
            AdapterError::ForeignIdentity => Self::ForeignThread,
            AdapterError::IdentityConflict => Self::OverlappingTurn,
            AdapterError::TurnIntentConflict => Self::MissingCorrelation,
            _ => Self::Other,
        }
    }

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::ForeignThread => "foreignThread",
            Self::OverlappingTurn => "overlappingTurn",
            Self::MissingCorrelation => "missingCorrelation",
            Self::Other => "other",
        }
    }
}

impl From<AdapterError> for IngressError {
    fn from(_: AdapterError) -> Self {
        Self::Identity
    }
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

impl From<ContractError> for IngressError {
    fn from(_: ContractError) -> Self {
        Self::Content
    }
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
