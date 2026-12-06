use crate::protocol::NativeCommand;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PendingKind {
    Configuration,
    ConfigurationModels,
    State,
    Models,
    SetModel,
    ThinkingLevels,
    Commands,
    SetThinkingLevel,
    SetAutoCompaction,
    NewSession,
    Resume,
    Prompt,
    Compact,
    Steer,
    ClearQueue,
    Abort,
    Native(NativeCommand),
}

impl PendingKind {
    pub(super) const fn starts_turn(self) -> bool {
        matches!(self, Self::Prompt | Self::Compact)
    }

    pub(super) const fn is_config(self) -> bool {
        matches!(
            self,
            Self::State
                | Self::SetModel
                | Self::ThinkingLevels
                | Self::SetThinkingLevel
                | Self::SetAutoCompaction
        )
    }

    pub(super) const fn awaits_large_reply(self) -> bool {
        !matches!(
            self,
            Self::Prompt
                | Self::Compact
                | Self::Steer
                | Self::ClearQueue
                | Self::Abort
                | Self::SetModel
                | Self::SetThinkingLevel
                | Self::SetAutoCompaction
                | Self::Native(_)
        )
    }

    pub(super) const fn command(self) -> &'static str {
        match self {
            Self::Configuration => "get_state",
            Self::ConfigurationModels => "get_available_models",
            Self::State => "get_state",
            Self::Models => "get_available_models",
            Self::SetModel => "set_model",
            Self::Commands => "get_commands",
            Self::ThinkingLevels => "get_available_thinking_levels",
            Self::SetThinkingLevel => "set_thinking_level",
            Self::SetAutoCompaction => "set_auto_compaction",

            Self::NewSession => "get_state",
            Self::Resume => "switch_session",
            Self::Prompt => "prompt",
            Self::Compact => "compact",
            Self::Steer => "steer",
            Self::ClearQueue => "clear_queue",
            Self::Abort => "abort",
            Self::Native(command) => command.wire(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PendingRequest {
    pub(super) kind: PendingKind,

    pub(super) owner: Option<u64>,

    pub(super) claimed_echo: Option<[u8; 32]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CompletedResponse {
    pub(super) command: String,
    pub(super) success: bool,
    pub(super) payload_fingerprint: u64,
}
