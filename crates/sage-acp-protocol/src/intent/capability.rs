use serde::{Deserialize, Deserializer, Serialize, de};

use crate::contract::{RequiredText, SchemaVersionV1};

/// Native goal operations admitted for this session. Missing operations fail closed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GoalCapabilities {
    /// Goal state is reported by the harness, independently of command support.
    #[serde(default)]
    pub observes: bool,
    pub set: bool,
    pub pause: bool,
    pub resume: bool,
    pub token_budget: bool,
    pub clear: bool,
}

impl GoalCapabilities {
    pub fn supported(&self) -> bool {
        self.observes || self.set || self.pause || self.resume || self.token_budget || self.clear
    }

    pub fn intersect(self, other: Self) -> Self {
        Self {
            observes: self.observes && other.observes,
            set: self.set && other.set,
            pause: self.pause && other.pause,
            resume: self.resume && other.resume,
            token_budget: self.token_budget && other.token_budget,
            clear: self.clear && other.clear,
        }
    }
}

fn no_goals(value: &GoalCapabilities) -> bool {
    !value.supported()
}

/// What one harness-process negotiation admits. Activation replaces this
/// snapshot on resume; it is not part of the native session's identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilitySnapshotV1 {
    pub schema_version: SchemaVersionV1,
    pub protocol_version: RequiredText<64>,
    pub new_session: bool,
    pub resume_session: bool,
    pub load_session: bool,
    pub close_session: bool,
    pub prompt: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub prompt_resources: bool,
    /// ACP `promptCapabilities.image`: the prompt may carry image blocks.
    #[serde(skip_serializing_if = "is_false")]
    pub prompt_images: bool,
    pub cancel: bool,
    pub rewind: super::RewindCapability,
    #[serde(skip_serializing_if = "is_false")]
    pub native_session_compact: bool,
    /// The harness lists sessions of the project started outside Sage and
    /// resumes one of them in a new Chat.
    #[serde(skip_serializing_if = "is_false")]
    pub native_session_import: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub native_review: bool,
    /// The harness lists and stops the commands it left running.
    #[serde(skip_serializing_if = "is_false")]
    pub native_background_terminals: bool,
    /// Sage reads one background task's output from what the harness
    /// reported for it, a bounded tail at a time.
    #[serde(skip_serializing_if = "is_false")]
    pub background_task_output_read: bool,
    #[serde(skip_serializing_if = "no_goals")]
    pub goal: GoalCapabilities,
    pub active_turn_steer: bool,
    pub child_conversation_projection: bool,
    pub child_transcript_read: bool,
    /// The harness takes a written reason with a refusal and shows it to
    /// the model, so the approval card may offer one.
    #[serde(skip_serializing_if = "is_false")]
    pub permission_reject_reason: bool,
    /// The model may be picked while a turn runs: the harness takes it
    /// between turns, so it applies from the next turn.
    #[serde(skip_serializing_if = "is_false")]
    pub model_change_during_turn: bool,
    pub collaboration_event_projection: bool,
    pub multi_root_extension_schema_id: Option<RequiredText<128>>,
    pub model_count: u16,
    pub config_count: u16,
}

impl CapabilitySnapshotV1 {
    /// An agent that starts, answers and stops a turn and offers nothing else.
    pub fn new(protocol_version: RequiredText<64>) -> Self {
        Self {
            schema_version: SchemaVersionV1,
            protocol_version,
            new_session: true,
            resume_session: false,
            load_session: false,
            close_session: false,
            prompt: true,
            prompt_resources: false,
            prompt_images: false,
            cancel: true,
            rewind: super::RewindCapability::default(),
            native_session_compact: false,
            native_session_import: false,
            native_review: false,
            native_background_terminals: false,
            background_task_output_read: false,
            goal: GoalCapabilities::default(),
            active_turn_steer: false,
            child_conversation_projection: false,
            child_transcript_read: false,
            permission_reject_reason: false,
            model_change_during_turn: false,
            collaboration_event_projection: false,
            multi_root_extension_schema_id: None,
            model_count: 0,
            config_count: 0,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CapabilitySnapshotWire {
    schema_version: SchemaVersionV1,
    protocol_version: RequiredText<64>,
    new_session: bool,
    resume_session: bool,
    load_session: bool,
    close_session: bool,
    prompt: bool,
    #[serde(default)]
    prompt_resources: bool,
    #[serde(default)]
    prompt_images: bool,
    cancel: bool,
    #[serde(default)]
    rewind: Option<super::RewindCapability>,
    /// Read old persisted snapshots without granting new capabilities.
    #[serde(default, rename = "nativeSessionFork")]
    _legacy_fork: bool,
    #[serde(default)]
    native_session_compact: bool,
    #[serde(default)]
    native_session_import: bool,
    #[serde(default)]
    native_review: bool,
    #[serde(default)]
    native_background_terminals: bool,
    #[serde(default)]
    background_task_output_read: bool,
    #[serde(default)]
    goal: GoalCapabilities,
    active_turn_steer: bool,
    child_conversation_projection: bool,
    child_transcript_read: bool,
    #[serde(default)]
    permission_reject_reason: bool,
    #[serde(default)]
    model_change_during_turn: bool,
    collaboration_event_projection: bool,
    multi_root_extension_schema_id: Option<RequiredText<128>>,
    model_count: u16,
    config_count: u16,
}

impl<'de> Deserialize<'de> for CapabilitySnapshotV1 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = CapabilitySnapshotWire::deserialize(deserializer)?;
        if wire.model_count > 128 || wire.config_count > 128 {
            return Err(de::Error::custom(
                "invalid capability snapshot version or count",
            ));
        }
        Ok(Self {
            schema_version: wire.schema_version,
            protocol_version: wire.protocol_version,
            new_session: wire.new_session,
            resume_session: wire.resume_session,
            load_session: wire.load_session,
            close_session: wire.close_session,
            prompt: wire.prompt,
            prompt_resources: wire.prompt_resources,
            prompt_images: wire.prompt_images,
            cancel: wire.cancel,
            rewind: wire
                .rewind
                .unwrap_or_else(|| super::RewindCapability::latest_fork(wire._legacy_fork)),
            native_session_compact: wire.native_session_compact,
            native_session_import: wire.native_session_import,
            native_review: wire.native_review,
            native_background_terminals: wire.native_background_terminals,
            background_task_output_read: wire.background_task_output_read,
            goal: wire.goal,
            active_turn_steer: wire.active_turn_steer,
            child_conversation_projection: wire.child_conversation_projection,
            child_transcript_read: wire.child_transcript_read,
            permission_reject_reason: wire.permission_reject_reason,
            model_change_during_turn: wire.model_change_during_turn,
            collaboration_event_projection: wire.collaboration_event_projection,
            multi_root_extension_schema_id: wire.multi_root_extension_schema_id,
            model_count: wire.model_count,
            config_count: wire.config_count,
        })
    }
}

fn is_false(value: &bool) -> bool {
    !value
}

/// One standard ACP `agentCapabilities.promptCapabilities` flag from an
/// `initialize` response. Only an explicit boolean `true` admits it, so an
/// absent, malformed or downgraded offer fails closed.
pub fn offers_prompt_capability(initialize: &serde_json::Value, name: &str) -> bool {
    initialize
        .get("result")
        .and_then(|result| result.get("agentCapabilities"))
        .and_then(|capabilities| capabilities.get("promptCapabilities"))
        .and_then(|prompt| prompt.get(name))
        .and_then(serde_json::Value::as_bool)
        == Some(true)
}
