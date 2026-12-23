#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    RefreshConfiguration,
    RefreshModels,
    Initialize,
    GetModels,
    SetModel {
        provider: String,
        id: String,
    },
    GetThinkingLevels,
    GetCommands,
    SetThinkingLevel {
        level: String,
    },
    SetAutoCompaction {
        enabled: bool,
    },
    NewSession,
    Prompt {
        turn_key: String,
        message: String,

        images: Vec<serde_json::Value>,
    },
    Compact {
        turn_key: String,
        instructions: Option<String>,
    },
    Steer {
        message: String,
        images: Vec<serde_json::Value>,
    },
    ClearQueue,
    Abort,
    GetState,
    Resume {
        session_id: String,
        path: String,
    },

    Native(NativeRequest),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeRequest {
    SessionStats,

    SessionName { name: String },

    AbortRetry,

    Clone,
    ForkMessages,
    Fork { entry_id: String },

    ForkState,

    ReturnToSession { path: String },
}

impl NativeRequest {
    pub(crate) const fn command(&self) -> NativeCommand {
        match self {
            Self::SessionStats => NativeCommand::SessionStats,
            Self::SessionName { .. } => NativeCommand::SessionName,
            Self::AbortRetry => NativeCommand::AbortRetry,
            Self::Clone => NativeCommand::Clone,
            Self::ForkMessages => NativeCommand::ForkMessages,
            Self::Fork { .. } => NativeCommand::Fork,
            Self::ForkState => NativeCommand::ForkState,
            Self::ReturnToSession { .. } => NativeCommand::ReturnToSession,
        }
    }

    pub(crate) fn into_fields(self) -> serde_json::Map<String, serde_json::Value> {
        let mut fields = serde_json::Map::new();
        match self {
            Self::SessionStats
            | Self::AbortRetry
            | Self::Clone
            | Self::ForkState
            | Self::ForkMessages => {}
            Self::Fork { entry_id } => {
                fields.insert("entryId".into(), serde_json::Value::String(entry_id));
            }
            Self::ReturnToSession { path } => {
                fields.insert("sessionPath".into(), serde_json::Value::String(path));
            }
            Self::SessionName { name } => {
                fields.insert("name".into(), serde_json::Value::String(name));
            }
        }
        fields
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeCommand {
    SessionStats,
    SessionName,
    AbortRetry,
    Clone,
    ForkMessages,
    Fork,
    ForkState,
    ReturnToSession,
}

impl NativeCommand {
    pub(crate) const fn wire(self) -> &'static str {
        match self {
            Self::SessionStats => "get_session_stats",
            Self::SessionName => "set_session_name",
            Self::AbortRetry => "abort_retry",
            Self::Clone => "clone",
            Self::ForkMessages => "get_fork_messages",
            Self::Fork => "fork",
            Self::ForkState => "get_state",
            Self::ReturnToSession => "switch_session",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outbound {
    pub command_id: String,
    pub line: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModelSummary {
    pub provider: String,
    pub id: String,
    pub name: String,
    pub context_window: Option<u32>,
    pub reasoning: bool,
    pub effort_levels: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StateSnapshot {
    pub model: Option<ModelSummary>,
    pub thinking_level: Option<String>,
    pub session_id: Option<String>,
    pub session_file: Option<String>,
    pub is_streaming: bool,
    pub auto_compaction: Option<bool>,
}

impl StateSnapshot {
    pub(crate) fn session_key(&self) -> Option<String> {
        self.session_file
            .as_deref()
            .and_then(session_file_key)
            .map(str::to_owned)
            .or_else(|| self.session_id.clone())
    }
}

pub(crate) fn session_file_key(file: &str) -> Option<&str> {
    std::path::Path::new(file)
        .file_name()?
        .to_str()?
        .strip_suffix(".jsonl")
        .filter(|stem| is_session_key(stem))
}

pub(crate) fn is_session_key(key: &str) -> bool {
    (1..=128).contains(&key.len())
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TerminalOutcome {
    Completed,

    Cancelled,

    Interrupted,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolOutcome {
    Completed,
    Failed,
    Declined,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct CompactionSummary {
    pub reason: Option<String>,
    pub tokens_before: Option<u64>,
    pub estimated_tokens_after: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AdapterOutput {
    Message(sage_acp_protocol::intent::NormalizedPayload),

    ConfigurationChanged,
    Configuration(StateSnapshot),
    InitializationProgress,
    Initialized,
    CommandAccepted {
        command: &'static str,
    },
    SessionOpened(String),
    State(StateSnapshot),
    Models(Vec<ModelSummary>),
    ModelSelected(ModelSummary),
    ThinkingLevels(Vec<String>),
    Commands(serde_json::Value),
    ThinkingSelected(String),
    AutoCompactionSelected(bool),
    TurnRunning {
        turn_key: String,
    },
    TurnTerminal {
        turn_key: String,
        outcome: TerminalOutcome,
    },
    FailureDetail {
        message: Option<String>,
    },
    AttemptFailed {
        attempt: u64,
        max_attempts: Option<u64>,
        message: String,
    },
    Retry {
        attempt: u64,
        max_attempts: Option<u64>,
        state: sage_acp_protocol::intent::session_event::SessionActivityState,
    },
    TextStarted {
        external_id: Option<String>,
    },

    TextDelta {
        text: String,
    },

    ThoughtDelta {
        text: String,
    },
    ThoughtStarted,
    ThoughtCompleted {
        outcome: TerminalOutcome,
    },
    TextCompleted {
        external_id: Option<String>,
        outcome: TerminalOutcome,
    },
    CompactionStarted,
    CompactionCompleted(CompactionSummary),
    CompactionInterrupted,
    CompactionFailed,
    ToolStarted {
        external_id: String,
        name: String,
        path: Option<String>,
        command: Option<String>,
        detail: Option<String>,
    },
    ToolUpdated {
        external_id: String,
        output: Option<String>,
    },
    ToolTerminal {
        external_id: String,
        outcome: ToolOutcome,
        output: Option<String>,

        exit_code: Option<i32>,
    },
    Image {
        media_type: String,
        data: String,
    },
    Usage {
        input_tokens: u64,
        output_tokens: u64,
    },
    Spend(sage_acp_protocol::usage::TurnSpendReport),
    PermissionRequested {
        external_id: String,
    },
    SteerResolved {
        command_id: String,
        accepted: bool,
    },
    Notice {
        level: sage_acp_protocol::intent::session_event::SessionNoticeLevel,
        source: &'static str,
        text: String,
    },
    DiagnosticNotice {
        level: sage_acp_protocol::intent::session_event::SessionNoticeLevel,
        source: &'static str,
        text: String,
    },
    Title(String),

    Chrome(super::chrome::ChromeUpdate),
    DialogCancelled {
        external_id: String,
    },
    DialogRefused {
        external_id: String,
    },

    QuestionCancelled {
        external_id: String,
    },
    AuthorityBlocked {
        external_id: String,
        tool: String,
    },
    Error {
        command_id: String,
        code: &'static str,

        message: Option<String>,
    },
    Unsupported {
        kind: String,
    },
    UnknownEventsSuppressed,

    NativeReply {
        command_id: String,
        command: NativeCommand,
        data: Option<serde_json::Value>,
    },
    DuplicateIgnored,
    LateIgnored,
    Absorbed,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AdapterError {
    #[error("Pi rejected the session configuration mutation")]
    ConfigMutationRejected,
    #[error("Pi prompting is unavailable until the curated artifact graph is admitted")]
    LaunchNotAdmitted,
    #[error("Pi command capacity is exhausted")]
    CommandCapacity,
    #[error("a Pi prompt is already active")]
    PromptAlreadyActive,
    #[error("Pi initialization is already active")]
    InitializationAlreadyActive,
    #[error("Pi session transition is blocked by active or pending work")]
    SessionTransitionBusy,
    #[error("Pi protocol record is malformed")]
    Malformed,
    #[error("Pi protocol record exceeds a mechanical limit: {0}")]
    Limit(&'static str),
    #[error("Pi response has a missing, foreign, duplicate, or mismatched command ID")]
    Correlation,
    #[error("Pi emitted activity without the exact active Turn")]
    StaleIntent,
    #[error("Pi ID-less event violated the active Turn grammar")]
    EventSequence,
    #[error("Pi emitted a conflicting terminal update")]
    TerminalConflict,
}
