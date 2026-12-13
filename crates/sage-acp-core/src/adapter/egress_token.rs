use sage_acp_protocol::intent::ExternalId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarnessReplyKind {
    FsRead,
    FsWrite,
    Elicitation,
    Rejected,
}

impl HarnessReplyKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FsRead => "fsRead",
            Self::FsWrite => "fsWrite",
            Self::Elicitation => "elicitation",
            Self::Rejected => "rejected",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EgressToken(EgressIntent);

#[derive(Debug, Clone, PartialEq, Eq)]
enum EgressIntent {
    Request(u64),
    NativeRpcContinuation(u64),
    ConfigHydration(u64),
    ProtocolNotification,
    Settling,
    CancelRequest(u64),
    CancelNotification,
    MandatoryDeny {
        request_id: ExternalId,
        replay: bool,
    },
    PermissionCancel {
        request_id: ExternalId,
    },
    PermissionAllow {
        request_id: ExternalId,
    },
    HarnessReply(HarnessReplyKind),
}

impl EgressToken {
    pub fn request(id: u64) -> Self {
        Self(EgressIntent::Request(id))
    }

    /// A binding-reserved next step of an already admitted native RPC.
    /// Idle pumps may write it without admitting an ordinary Turn request.
    pub fn native_rpc_continuation(id: u64) -> Self {
        Self(EgressIntent::NativeRpcContinuation(id))
    }

    /// A binding-reserved idle configuration read (e.g. state or thinking-level hydration).
    /// Idle pumps may write it without requiring an active turn.
    pub fn config_hydration(id: u64) -> Self {
        Self(EgressIntent::ConfigHydration(id))
    }

    pub fn protocol_notification() -> Self {
        Self(EgressIntent::ProtocolNotification)
    }

    /// A frame that answers or stops what the harness started on its own
    /// and starts nothing itself, so an idle pump may write it too.
    pub fn settling() -> Self {
        Self(EgressIntent::Settling)
    }

    /// What an idle pump may write: a settling frame, a reply to a harness
    /// request, the next step of an admitted native RPC, or a dialog's
    /// cancellation. Anything else needs its own command admission.
    pub fn idle_writable(&self) -> bool {
        matches!(
            self.0,
            EgressIntent::Settling
                | EgressIntent::HarnessReply(_)
                | EgressIntent::NativeRpcContinuation(_)
                | EgressIntent::ConfigHydration(_)
                | EgressIntent::PermissionCancel { .. }
        )
    }

    pub fn cancel_request(id: u64) -> Self {
        Self(EgressIntent::CancelRequest(id))
    }

    pub fn cancel_notification() -> Self {
        Self(EgressIntent::CancelNotification)
    }

    pub fn mandatory_deny(request_id: ExternalId, replay: bool) -> Self {
        Self(EgressIntent::MandatoryDeny { request_id, replay })
    }

    pub fn permission_allow(request_id: ExternalId) -> Self {
        Self(EgressIntent::PermissionAllow { request_id })
    }

    pub fn permission_cancel(request_id: ExternalId) -> Self {
        Self(EgressIntent::PermissionCancel { request_id })
    }

    /// A reply to a harness-initiated request (such as client FS read/write,
    /// elicitation refusal, or safe RPC error reply). Replies are non-control
    /// and idle/activation writable so large replies never trip the 32 KiB
    /// control cap or tear down between turns.
    pub fn harness_reply(kind: HarnessReplyKind) -> Self {
        Self(EgressIntent::HarnessReply(kind))
    }

    pub fn is_reply(&self) -> bool {
        matches!(self.0, EgressIntent::HarnessReply(_))
    }

    pub fn reply_kind(&self) -> Option<HarnessReplyKind> {
        match self.0 {
            EgressIntent::HarnessReply(kind) => Some(kind),
            _ => None,
        }
    }

    pub fn is_mandatory(&self) -> bool {
        self.deny_request().is_some() || self.cancelled_permission_request().is_some()
    }

    pub fn is_control(&self) -> bool {
        matches!(
            self.0,
            EgressIntent::CancelRequest(_)
                | EgressIntent::CancelNotification
                | EgressIntent::MandatoryDeny { .. }
                | EgressIntent::PermissionCancel { .. }
                | EgressIntent::PermissionAllow { .. }
        )
    }

    pub fn request_id(&self) -> Option<u64> {
        match self.0 {
            EgressIntent::Request(id)
            | EgressIntent::NativeRpcContinuation(id)
            | EgressIntent::ConfigHydration(id)
            | EgressIntent::CancelRequest(id) => Some(id),
            _ => None,
        }
    }

    pub fn deny_request(&self) -> Option<(&str, bool)> {
        match &self.0 {
            EgressIntent::MandatoryDeny { request_id, replay } => {
                Some((request_id.as_str(), *replay))
            }
            _ => None,
        }
    }

    pub fn allow_request(&self) -> Option<&str> {
        match &self.0 {
            EgressIntent::PermissionAllow { request_id } => Some(request_id.as_str()),
            _ => None,
        }
    }

    pub fn cancelled_permission_request(&self) -> Option<&str> {
        match &self.0 {
            EgressIntent::PermissionCancel { request_id } => Some(request_id.as_str()),
            _ => None,
        }
    }

    pub fn is_notification(&self) -> bool {
        matches!(
            self.0,
            EgressIntent::ProtocolNotification
                | EgressIntent::Settling
                | EgressIntent::CancelNotification
        )
    }

    pub fn is_cancel(&self) -> bool {
        self.is_control() && (self.request_id().is_some() || self.is_notification())
    }
}
