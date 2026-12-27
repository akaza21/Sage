use sage_acp_protocol::lifecycle::SessionState;
use serde::{Deserialize, Serialize};

/// Rust prompt cap including attached context (matches `composerDisabledReason.ts`).
pub const MAX_EFFECTIVE_PROMPT_BYTES: usize = 100_000;

pub const SESSION_PROMPT_REFUSAL: &str =
    "The selected harness cannot accept prompts in this session.";

const WAIT_PROJECT_LOADING: &str = "Wait for the project to finish loading.";
const WAIT_ACTION_BUSY: &str = "Wait for the current action to finish.";
const WAIT_ACTIVE_TURN: &str = "Wait for the active turn to finish.";
const WAIT_CHECKING_HARNESS: &str = "Wait while Sage checks the selected harness.";
const WAIT_SAVING_QUEUED: &str = "Saving queued message.";
const WAIT_LOADING_HISTORY: &str = "Loading chat history.";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ComposerHarnessDiscoveryPhase {
    #[default]
    Idle,
    Checking,
    Ready,
    SignInRequired,
    Waiting,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerAvailabilityInput {
    pub action_busy: bool,
    pub active_turn: bool,
    pub available_binding: bool,
    pub chat_load_failed: bool,
    #[serde(default)]
    pub chat_loading: bool,
    pub harness_available: bool,
    #[serde(default)]
    pub harness_installing: bool,
    #[serde(default)]
    pub is_development_harness: bool,
    #[serde(default)]
    pub harness_discovery_phase: ComposerHarnessDiscoveryPhase,
    pub project_transitioning: bool,
    #[serde(default)]
    pub selected_harness_name: Option<String>,
    pub use_native_acp: bool,
    #[serde(default)]
    pub session_state: Option<SessionState>,
    #[serde(default = "default_true")]
    pub session_can_prompt: bool,
    #[serde(default)]
    pub session_can_steer: bool,
    #[serde(default)]
    pub effective_prompt_bytes: usize,
    #[serde(default)]
    pub typed_bytes: usize,
    #[serde(default = "default_true")]
    pub has_prompt_content: bool,
}

impl Default for ComposerAvailabilityInput {
    fn default() -> Self {
        Self {
            action_busy: false,
            active_turn: false,
            available_binding: false,
            chat_load_failed: false,
            chat_loading: false,
            harness_available: false,
            harness_installing: false,
            is_development_harness: false,
            harness_discovery_phase: ComposerHarnessDiscoveryPhase::Idle,
            project_transitioning: false,
            selected_harness_name: None,
            use_native_acp: false,
            session_state: None,
            session_can_prompt: true,
            session_can_steer: false,
            effective_prompt_bytes: 0,
            typed_bytes: 0,
            has_prompt_content: true,
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerViewModel {
    pub disabled_reason: Option<String>,
    pub is_transient_wait: bool,
    pub can_send: bool,
    pub can_queue: bool,
    pub can_steer: bool,
    pub harness_status: String,
}

pub fn is_transient_wait_reason(reason: Option<&str>) -> bool {
    matches!(
        reason,
        Some(
            WAIT_PROJECT_LOADING
                | WAIT_ACTION_BUSY
                | WAIT_ACTIVE_TURN
                | WAIT_CHECKING_HARNESS
                | WAIT_SAVING_QUEUED
                | WAIT_LOADING_HISTORY
        )
    )
}

fn format_session_state(state: SessionState) -> &'static str {
    match state {
        SessionState::Active => "Live",
        SessionState::Created => "Created",
        SessionState::Starting => "Starting",
        SessionState::Ready => "Ready",
        SessionState::Recovering => "Recovering",
        SessionState::Closing => "Closing",
        SessionState::Closed => "Closed",
        SessionState::Failed => "Failed",
        SessionState::Incompatible => "Incompatible",
    }
}

fn resolve_harness_status(input: &ComposerAvailabilityInput) -> String {
    if input.selected_harness_name.is_none() {
        return "No harness".to_owned();
    }
    match input.harness_discovery_phase {
        ComposerHarnessDiscoveryPhase::Checking => return "Checking".to_owned(),
        ComposerHarnessDiscoveryPhase::SignInRequired => return "Sign in required".to_owned(),
        ComposerHarnessDiscoveryPhase::Waiting => return "Waiting for sign in".to_owned(),
        ComposerHarnessDiscoveryPhase::Error => return "Unavailable".to_owned(),
        ComposerHarnessDiscoveryPhase::Idle | ComposerHarnessDiscoveryPhase::Ready => {}
    }
    if input.is_development_harness {
        return "Test simulator".to_owned();
    }
    if !input.harness_available {
        return if input.harness_installing {
            "Installing"
        } else {
            "Unavailable"
        }
        .to_owned();
    }
    match input.session_state {
        Some(state) => format_session_state(state).to_owned(),
        None => "Ready".to_owned(),
    }
}

fn non_turn_blocker(input: &ComposerAvailabilityInput) -> Option<String> {
    if input.project_transitioning {
        return Some(WAIT_PROJECT_LOADING.to_owned());
    }
    if input.action_busy {
        return Some(WAIT_ACTION_BUSY.to_owned());
    }
    let Some(name) = input.selected_harness_name.as_deref() else {
        return Some("Choose an available harness before sending.".to_owned());
    };
    if input.harness_discovery_phase == ComposerHarnessDiscoveryPhase::Checking {
        return Some(WAIT_CHECKING_HARNESS.to_owned());
    }
    if matches!(
        input.harness_discovery_phase,
        ComposerHarnessDiscoveryPhase::SignInRequired | ComposerHarnessDiscoveryPhase::Waiting
    ) {
        return Some("Finish signing in before sending.".to_owned());
    }
    if !input.harness_available {
        return Some(format!("{name} is unavailable."));
    }
    if input.use_native_acp && !input.available_binding {
        return Some(format!("{name} isn't set up for Sage yet."));
    }
    if input.use_native_acp && input.chat_load_failed {
        return Some("This chat failed to load. Retry to send a prompt.".to_owned());
    }
    if input.use_native_acp && input.chat_loading {
        return Some(WAIT_LOADING_HISTORY.to_owned());
    }
    if input.typed_bytes > MAX_EFFECTIVE_PROMPT_BYTES {
        let kb = input.typed_bytes.div_ceil(1_000);
        let max_kb = MAX_EFFECTIVE_PROMPT_BYTES / 1_000;
        return Some(format!(
            "This text is too long to send ({kb} of {max_kb} KB). Save it as a file in the project and name it with @."
        ));
    }
    if input.effective_prompt_bytes > MAX_EFFECTIVE_PROMPT_BYTES {
        let kb = input.effective_prompt_bytes.div_ceil(1_000);
        let max_kb = MAX_EFFECTIVE_PROMPT_BYTES / 1_000;
        return Some(format!(
            "This message and its attached context are too large to send ({kb} of {max_kb} KB). Remove an annotation or shorten a comment."
        ));
    }
    None
}

/// Pure Rust projection matching `composerDisabledReason` + `isTransientWaitReason` + `harnessStatus`.
pub fn project_composer_view(input: &ComposerAvailabilityInput) -> ComposerViewModel {
    let disabled_reason = if input.project_transitioning {
        Some(WAIT_PROJECT_LOADING.to_owned())
    } else if input.action_busy {
        Some(WAIT_ACTION_BUSY.to_owned())
    } else if input.active_turn {
        Some(WAIT_ACTIVE_TURN.to_owned())
    } else if let Some(reason) = non_turn_blocker(input) {
        Some(reason)
    } else if !input.session_can_prompt {
        Some(SESSION_PROMPT_REFUSAL.to_owned())
    } else {
        None
    };

    let is_transient_wait = is_transient_wait_reason(disabled_reason.as_deref());
    let base_ready = non_turn_blocker(input).is_none() && input.has_prompt_content;
    let can_send = disabled_reason.is_none() && input.has_prompt_content;
    let can_queue = input.active_turn && base_ready;
    let can_steer = input.active_turn && input.session_can_steer && base_ready;

    ComposerViewModel {
        disabled_reason,
        is_transient_wait,
        can_send,
        can_queue,
        can_steer,
        harness_status: resolve_harness_status(input),
    }
}
