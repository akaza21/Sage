use crate::{process::TreeExit, redaction::sanitize_diagnostic_text};
use sage_acp_protocol::lifecycle::{TurnTerminalOutcome, TurnTerminalReason};

const DETAIL_CHARS: usize = 512;

pub(crate) fn harness_exited(exit: Option<TreeExit>) -> Option<String> {
    let detail = match exit? {
        TreeExit::Exited { code: Some(code) } => format!("harness process exited with code {code}"),
        TreeExit::Exited { code: None } => {
            "harness process exited without reporting an exit code".to_owned()
        }
        TreeExit::Cancelled => "harness process was terminated by Sage".to_owned(),
        TreeExit::Deadline => "harness process exceeded its shutdown deadline".to_owned(),
        TreeExit::ProtocolFailure => "harness process stream failed before a clean exit".to_owned(),
        TreeExit::ParentShutdown => {
            "harness process was stopped by Sage before this turn finished".to_owned()
        }
    };
    bound(detail)
}

/// The runner can stop on a stream failure before the root process's exit is
/// known; the exit observed afterwards still carries the real exit code.
pub fn observed_exit(runner: TreeExit, root: TreeExit) -> TreeExit {
    match (runner, root) {
        (TreeExit::ProtocolFailure | TreeExit::Exited { code: None }, TreeExit::Exited { .. }) => {
            root
        }
        _ => runner,
    }
}

/// Why a turn ended when its runtime died or was torn down under it. A cause
/// the driver already classified wins over the bare tree exit; the harness's
/// own error, when it reported one, follows Sage's description of the exit.
/// Recovery fails the turn, so a Sage-requested teardown is never reported
/// as a user cancellation.
pub fn runtime_lost(
    exit: TreeExit,
    teardown: Option<TurnTerminalOutcome>,
    harness_error: Option<&str>,
) -> TurnTerminalOutcome {
    let (reason, described) = match teardown.map(|outcome| (outcome.reason, outcome.message)) {
        Some((TurnTerminalReason::HarnessExited, _)) => {
            let code = match exit {
                TreeExit::Exited { code } => code,
                _ => None,
            };
            (
                TurnTerminalReason::HarnessExited,
                harness_exited(Some(TreeExit::Exited { code })),
            )
        }
        Some((TurnTerminalReason::CancelledByUser, _)) => (
            TurnTerminalReason::Other,
            harness_exited(Some(TreeExit::Cancelled)),
        ),
        Some((reason, message)) => (reason, message.or_else(|| harness_exited(Some(exit)))),
        None => (exit_reason(exit), harness_exited(Some(exit))),
    };
    outcome(reason, with_harness_error(described, exit, harness_error))
}

/// Sage's description of a harness exit, followed by the harness's own
/// error when it reported one.
pub fn harness_exited_with_error(exit: TreeExit, harness_error: Option<&str>) -> Option<String> {
    with_harness_error(harness_exited(Some(exit)), exit, harness_error)
}

/// A tree Sage stopped did not fail on its own, so its last stderr error is
/// not the cause.
fn with_harness_error(
    described: Option<String>,
    exit: TreeExit,
    harness_error: Option<&str>,
) -> Option<String> {
    let harness_error = match exit {
        TreeExit::Cancelled | TreeExit::ParentShutdown => None,
        _ => sanitized(harness_error),
    };
    match (described, harness_error) {
        (Some(described), Some(error)) => bound(format!("{described}: {error}")),
        (described, error) => described.or(error).and_then(bound),
    }
}

/// The cause recorded when Sage settles a runtime whose exit its runner did
/// not observe, so it can name neither an exit code nor a harness error.
pub fn runtime_stopped() -> TurnTerminalOutcome {
    let message = "harness process stopped before this turn finished";
    outcome(TurnTerminalReason::Other, Some(message.to_owned()))
}

/// The cause recorded on startup for a turn whose runtime outlived the
/// previous Sage process.
pub fn sage_closed() -> TurnTerminalOutcome {
    let message = "Sage closed before this turn finished";
    outcome(TurnTerminalReason::AppClosed, Some(message.to_owned()))
}

fn outcome(reason: TurnTerminalReason, message: Option<String>) -> TurnTerminalOutcome {
    TurnTerminalOutcome {
        reason,
        message,
        remediation: None,
        resets_at_ms: None,
    }
}

fn exit_reason(exit: TreeExit) -> TurnTerminalReason {
    match exit {
        TreeExit::Exited { .. } => TurnTerminalReason::HarnessExited,
        TreeExit::ProtocolFailure => TurnTerminalReason::ProtocolError,
        TreeExit::Deadline => TurnTerminalReason::Timeout,
        TreeExit::ParentShutdown => TurnTerminalReason::AppClosed,
        TreeExit::Cancelled => TurnTerminalReason::Other,
    }
}

pub fn protocol_error(summary: &str) -> Option<String> {
    bound(sanitize_diagnostic_text(summary))
}

pub fn auth_required(message: Option<&str>) -> Option<String> {
    bound(sanitized(message)?)
}

pub fn remediation(value: Option<&'static str>) -> Option<String> {
    bound(value?.trim().to_owned())
}

pub fn refused_version(observed: &str, characterised: &[&str]) -> Option<String> {
    let observed = sanitized(Some(observed))?;
    let detail = if characterised.is_empty() {
        format!("harness reported protocol version {observed}, which Sage has not characterised")
    } else {
        format!(
            "harness reported protocol version {observed}, but Sage supports {}",
            characterised.join(", ")
        )
    };
    bound(detail)
}

fn sanitized(value: Option<&str>) -> Option<String> {
    let value = sanitize_diagnostic_text(value?.trim());
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn bound(detail: String) -> Option<String> {
    if detail.is_empty() {
        return None;
    }
    if detail.chars().nth(DETAIL_CHARS).is_none() {
        return Some(detail);
    }
    Some(detail.chars().take(DETAIL_CHARS - 1).chain(['…']).collect())
}
