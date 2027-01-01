//! Capability-driven per-message Fork / Rewind / Retry actions (`H1`, `O4`, `P1-2`, `CC6`).
//!
//! Driven strictly by `RewindCapability`, `TurnProjection.has_file_checkpoint`, and continuation
//! session residency (zero harness-name branching); unsupported Fork is disabled, Rewind hidden.

use sage_acp_protocol::intent::{RewindCapability, RewindTargets};
use sage_acp_protocol::lifecycle::TurnState;

/// Inputs used to derive valid per-turn message actions strictly from declared capability.
#[derive(Debug, Clone, Copy)]
pub struct TurnActionInput {
    pub rewind: RewindCapability,
    pub turn_state: TurnState,
    pub turn_is_latest: bool,
    pub turn_has_target: bool,
    pub next_turn_has_target: bool,
    pub turn_in_current_session: bool,
    pub turn_has_file_changes: bool,
    pub turn_has_command_changes: bool,
    pub turn_has_file_checkpoint: bool,
    pub turns_removed: usize,
    pub session_is_hot: bool,
    pub session_can_resume: bool,
    pub harness_available: bool,
    pub parent_chat_exists: bool,
    pub in_flight: bool,
    pub read_only: bool,
    pub chat_running: bool,
}

/// Observable per-turn message actions admitted by the session's `RewindCapability`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TurnMessageActions {
    pub can_fork: bool,
    pub fork_disabled_reason: Option<&'static str>,
    pub can_rewind_conversation: bool,
    pub rewind_disabled_reason: Option<&'static str>,
    pub can_rewind_files: bool,
    pub files_stay_changed: bool,
    pub retry_uses_rewind: bool,
    pub turns_removed: usize,
    pub in_flight: bool,
}

/// Computes which Fork / Rewind / Retry-in-place controls are valid for a turn strictly from
/// its session's declared `RewindCapability`, checkpoint availability, and residency
/// (never by harness name).
pub fn resolve_turn_message_actions(input: TurnActionInput) -> TurnMessageActions {
    if input.read_only || input.chat_running || !input.turn_state.is_terminal() {
        return TurnMessageActions::default();
    }
    let rewind = input.rewind;
    let rewinds_latest_only = rewind.targets == RewindTargets::LatestTurn;
    let forks_latest_only = rewind.fork_latest || rewinds_latest_only;
    // The start of the next turn is what Claude forks from, the end of this one what Codex does.
    let has_fork_target = input.turn_is_latest
        || (!forks_latest_only && input.next_turn_has_target && input.turn_has_target);
    let inherited = !input.turn_in_current_session;
    let fork_disabled_reason = if !rewind.fork_at {
        Some("This agent does not support forking conversations.")
    } else if !has_fork_target {
        None
    } else if input.turn_state != TurnState::Completed {
        Some("This answer was cut off before it finished, so it cannot be forked.")
    } else if !input.harness_available {
        Some("Install or enable this harness in Settings, Harnesses to fork.")
    } else if !input.session_is_hot && !input.session_can_resume {
        Some("This session cannot be resumed right now.")
    } else if inherited && !input.parent_chat_exists {
        Some("The parent chat was deleted, so this inherited turn cannot be forked.")
    } else if inherited && forks_latest_only {
        Some("Forking inherited history is only available from the parent chat's latest turn.")
    } else {
        None
    };
    let can_fork = has_fork_target && fork_disabled_reason.is_none();
    let has_rewind_target = if rewinds_latest_only {
        input.turn_is_latest
    } else {
        input.turn_has_target
    };
    let rewinds = rewind.effects.conversation && has_rewind_target;
    let rewind_disabled_reason = (rewinds && inherited)
        .then_some("Rewind is only available for messages in the agent's current session.");
    let can_wake_for_rewind =
        input.session_can_resume && (!rewinds_latest_only || !rewind.runtime_checkpoint);
    let can_rewind_conversation = rewinds
        && !inherited
        && (input.session_is_hot
            || can_wake_for_rewind
            || (rewind.on_resume && !rewinds_latest_only));
    let has_any_changes = input.turn_has_file_changes || input.turn_has_command_changes;
    let native_file_rewind =
        rewind.effects.files && rewind.effects.file_preview && input.turn_has_file_changes;
    let checkpoint_file_rewind = input.turn_has_file_checkpoint && has_any_changes;
    // Offer Restore files when either native file preview covers tool edits OR a durable Git
    // turn checkpoint covers tool/command edits on a hot or resumable session.
    let can_rewind_files = can_rewind_conversation
        && (input.session_is_hot || input.session_can_resume)
        && (native_file_rewind || checkpoint_file_rewind);
    let files_stay_changed = can_rewind_conversation
        && !(checkpoint_file_rewind && can_rewind_files)
        && (input.turn_has_command_changes || (input.turn_has_file_changes && !can_rewind_files));
    // P1-2: Retry-in-place rewinds ONLY on the latest turn so older turns never delete later turns.
    let retry_uses_rewind = can_rewind_conversation && input.turn_is_latest;
    TurnMessageActions {
        can_fork,
        fork_disabled_reason,
        can_rewind_conversation,
        rewind_disabled_reason,
        can_rewind_files,
        files_stay_changed,
        retry_uses_rewind,
        turns_removed: if can_rewind_conversation {
            input.turns_removed.max(1)
        } else {
            0
        },
        in_flight: input.in_flight,
    }
}
