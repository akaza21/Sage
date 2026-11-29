#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::acp::bindings::pi::runtime) enum RequestKind {
    InitializeFirst,
    InitializeSecond,
    Models,
    SetModel,
    RefreshState,
    ThinkingLevels,
    Commands,
    SetThinkingLevel,
    SetAutoCompaction,
    NewSession,
    ResumeSession,
    Prompt,
    Steer,
    ClearQueue,
    Cancel,
    /// A native RPC, written straight to Pi whether idle or mid-Turn.
    Native,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::acp::bindings::pi::runtime) enum DeliveryPhase {
    Reserved,
    Queued,
}

pub(in crate::acp::bindings::pi::runtime) struct RequestReservation {
    pub(in crate::acp::bindings::pi::runtime) command_id: String,
    pub(in crate::acp::bindings::pi::runtime) kind: RequestKind,
    pub(in crate::acp::bindings::pi::runtime) phase: DeliveryPhase,
}
