#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::runtime) enum RequestKind {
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

    Native,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::runtime) enum DeliveryPhase {
    Reserved,
    Queued,
}

pub(in crate::runtime) struct RequestReservation {
    pub(in crate::runtime) command_id: String,
    pub(in crate::runtime) kind: RequestKind,
    pub(in crate::runtime) phase: DeliveryPhase,
}
