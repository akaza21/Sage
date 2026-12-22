use sage_acp_protocol::lifecycle::{TurnState, TurnTerminalReason};
use sage_acp_store::{ChatStatus, TurnStatus};
use serde::Serialize;

/// Presentation status badge for a chat row in the Agent navigation rail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RailSessionStatus {
    Idle,
    Working,
    Waiting,
    Complete,
    Interrupted,
    Failed,
}

/// Actionable attention indicator for a chat row waiting on the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RailAttention {
    Approval,
    Input,
    SignIn,
}

/// Deterministic, GPUI-ready rail badge/attention projection owned by Rust.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatRailStatusViewModel {
    pub status: RailSessionStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attention: Option<RailAttention>,
    pub label: &'static str,
    pub live: bool,
}

impl ChatRailStatusViewModel {
    pub fn new(status: RailSessionStatus, attention: Option<RailAttention>) -> Self {
        Self {
            status,
            attention,
            label: rail_label(status, attention),
            live: matches!(
                status,
                RailSessionStatus::Working | RailSessionStatus::Waiting
            ),
        }
    }

    pub fn with_open_request(self, attention: Option<RailAttention>) -> Self {
        attention.map_or(self, |attention| {
            Self::new(RailSessionStatus::Waiting, Some(attention))
        })
    }
}

/// Wire envelope combining durable `ChatStatus` with its Rust-projected rail view model.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatStatusView {
    #[serde(flatten)]
    pub status: ChatStatus,
    pub rail: ChatRailStatusViewModel,
}

/// Shared typed stop/failure classification used by both the sidebar rail and transcript banners
/// (`S-109`) so neither surface disagrees on user-cancelled, app-closed, interrupted, or failed turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnStopOutcome {
    CancelledByUser,
    AppClosed,
    Interrupted,
    Failed,
}

/// Classifies a non-completed terminal turn strictly from its typed `(TurnState, TurnTerminalReason)`.
pub fn classify_turn_stop(state: TurnState, reason: Option<TurnTerminalReason>) -> TurnStopOutcome {
    match reason {
        Some(TurnTerminalReason::AppClosed) => TurnStopOutcome::AppClosed,
        Some(TurnTerminalReason::CancelledByUser) => TurnStopOutcome::CancelledByUser,
        _ => match state {
            TurnState::Cancelled => TurnStopOutcome::CancelledByUser,
            TurnState::Interrupted => TurnStopOutcome::Interrupted,
            _ => TurnStopOutcome::Failed,
        },
    }
}

fn rail_status_for_turn(turn: Option<&TurnStatus>) -> RailSessionStatus {
    let Some(turn) = turn else {
        return RailSessionStatus::Idle;
    };
    if turn.background {
        return RailSessionStatus::Working;
    }
    match turn.state {
        TurnState::Completed => RailSessionStatus::Complete,
        TurnState::WaitingApproval | TurnState::WaitingUser => RailSessionStatus::Waiting,
        TurnState::Queued
        | TurnState::Sending
        | TurnState::Running
        | TurnState::WaitingModel
        | TurnState::WaitingTool
        | TurnState::Cancelling => RailSessionStatus::Working,
        TurnState::Cancelled
        | TurnState::Interrupted
        | TurnState::Failed
        | TurnState::DeliveryUnknown => {
            let reason = turn.terminal_reason.or_else(|| {
                turn.interrupted_on_close
                    .then_some(TurnTerminalReason::AppClosed)
            });
            match classify_turn_stop(turn.state, reason) {
                TurnStopOutcome::CancelledByUser => RailSessionStatus::Idle,
                TurnStopOutcome::AppClosed | TurnStopOutcome::Interrupted => {
                    RailSessionStatus::Interrupted
                }
                TurnStopOutcome::Failed => RailSessionStatus::Failed,
            }
        }
    }
}

fn rail_attention_for_turn(turn: Option<&TurnStatus>) -> Option<RailAttention> {
    let turn = turn?;
    match turn.state {
        TurnState::WaitingApproval => Some(RailAttention::Approval),
        TurnState::WaitingUser => Some(RailAttention::Input),
        TurnState::Cancelled => None,
        _ if turn.sign_in => Some(RailAttention::SignIn),
        _ => None,
    }
}

fn rail_label(status: RailSessionStatus, attention: Option<RailAttention>) -> &'static str {
    if status == RailSessionStatus::Failed && attention == Some(RailAttention::SignIn) {
        return "Sign in";
    }
    match status {
        RailSessionStatus::Working => "Working…",
        RailSessionStatus::Waiting => "Needs input",
        RailSessionStatus::Interrupted => "Interrupted",
        RailSessionStatus::Failed => "Failed",
        RailSessionStatus::Complete => "Done",
        RailSessionStatus::Idle => "",
    }
}

pub fn project_chat_rail_status(turn: Option<&TurnStatus>) -> ChatRailStatusViewModel {
    ChatRailStatusViewModel::new(rail_status_for_turn(turn), rail_attention_for_turn(turn))
}

pub fn project_chat_status(status: ChatStatus) -> ChatStatusView {
    let rail = project_chat_rail_status(status.latest_turn.as_ref());
    ChatStatusView { status, rail }
}
