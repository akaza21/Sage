use sage_acp_protocol::lifecycle::SessionState;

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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ComposerHarnessDiscoveryPhase {
    #[default]
    Idle,
    Checking,
    Ready,
    SignInRequired,
    Waiting,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerAvailabilityInput {
    pub action_busy: bool,
    pub active_turn: bool,
    pub available_binding: bool,
    pub chat_load_failed: bool,
    pub chat_loading: bool,
    pub harness_available: bool,
    pub harness_installing: bool,
    pub is_development_harness: bool,
    pub harness_discovery_phase: ComposerHarnessDiscoveryPhase,
    pub project_transitioning: bool,
    pub selected_harness_name: Option<String>,
    pub use_native_acp: bool,
    pub session_state: Option<SessionState>,
    pub session_can_prompt: bool,
    pub session_can_steer: bool,
    pub effective_prompt_bytes: usize,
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
            has_prompt_content: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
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

fn resolve_harness_status(input: &ComposerAvailabilityInput) -> &'static str {
    use ComposerHarnessDiscoveryPhase::{Checking, Error, Idle, Ready, SignInRequired, Waiting};
    if input.selected_harness_name.is_none() {
        return "No harness";
    }
    match input.harness_discovery_phase {
        Checking => "Checking",
        SignInRequired => "Sign in required",
        Waiting => "Waiting for sign in",
        Error => "Unavailable",
        Idle | Ready if input.is_development_harness => "Test simulator",
        Idle | Ready if input.harness_available => {
            input.session_state.map_or("Ready", format_session_state)
        }
        Idle | Ready if input.harness_installing => "Installing",
        Idle | Ready => "Unavailable",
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
    let blocker = non_turn_blocker(input);
    let base_ready = blocker.is_none() && input.has_prompt_content;
    let disabled_reason = if input.active_turn && !input.project_transitioning && !input.action_busy
    {
        Some(WAIT_ACTIVE_TURN.to_owned())
    } else {
        blocker.or_else(|| (!input.session_can_prompt).then(|| SESSION_PROMPT_REFUSAL.to_owned()))
    };

    ComposerViewModel {
        is_transient_wait: is_transient_wait_reason(disabled_reason.as_deref()),
        can_send: disabled_reason.is_none() && input.has_prompt_content,
        can_queue: input.active_turn && base_ready,
        can_steer: input.active_turn && input.session_can_steer && base_ready,
        disabled_reason,
        harness_status: resolve_harness_status(input).to_owned(),
    }
}
