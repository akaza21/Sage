use sage_acp_core::TreeExit;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ShutdownObservability {
    Intentional,
    Failure,
}

pub(super) fn shutdown_observability(
    reason: TreeExit,
    durable_terminal: bool,
    termination_succeeded: bool,
) -> ShutdownObservability {
    if durable_terminal && termination_succeeded && matches!(reason, TreeExit::Cancelled) {
        ShutdownObservability::Intentional
    } else {
        ShutdownObservability::Failure
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ZeroProcessDisposition {
    Park,
    Recover,
    Retain,
}

pub(super) fn zero_process_disposition(
    exit: TreeExit,
    observability: ShutdownObservability,
    already_closed: bool,
    durable_completed: bool,
    durable_cancelled: bool,
) -> ZeroProcessDisposition {
    let durable_terminal = already_closed || durable_completed || durable_cancelled;
    if exit == TreeExit::Cancelled && !durable_terminal {
        ZeroProcessDisposition::Retain
    } else if durable_completed && matches!(observability, ShutdownObservability::Intentional) {
        ZeroProcessDisposition::Park
    } else if !already_closed
        && (!durable_terminal || matches!(observability, ShutdownObservability::Failure))
    {
        ZeroProcessDisposition::Recover
    } else {
        ZeroProcessDisposition::Retain
    }
}

pub(super) fn zero_process_terminalized(
    disposition: ZeroProcessDisposition,
    durable_terminal: bool,
    recovered_after_exit: bool,
) -> bool {
    match disposition {
        ZeroProcessDisposition::Recover => recovered_after_exit,
        ZeroProcessDisposition::Park | ZeroProcessDisposition::Retain => durable_terminal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ShutdownObservability::{Failure, Intentional};
    use ZeroProcessDisposition::{Park, Recover, Retain};

    #[test]
    fn only_a_clean_cancel_after_a_durable_end_counts_as_intentional() {
        for (exit, terminated, expected) in [
            (TreeExit::Cancelled, true, Intentional),
            (TreeExit::Cancelled, false, Failure),
            (TreeExit::ProtocolFailure, true, Failure),
        ] {
            assert_eq!(
                shutdown_observability(exit, true, terminated),
                expected,
                "{exit:?}, terminated: {terminated}"
            );
        }
    }

    #[test]
    fn an_unsolicited_exit_recovers_and_a_requested_one_parks_or_leaves_it_to_its_requester() {
        let died = (TreeExit::ProtocolFailure, Failure);
        for ((exit, observed), [closed, completed, cancelled], expected) in [
            (
                (TreeExit::Cancelled, Intentional),
                [false, true, false],
                Park,
            ),
            ((TreeExit::Cancelled, Failure), [false; 3], Retain),
            (died, [false; 3], Recover),
            (died, [false, true, false], Recover),
            (died, [false, false, true], Recover),
            (died, [true, false, false], Retain),
        ] {
            assert_eq!(
                zero_process_disposition(exit, observed, closed, completed, cancelled),
                expected,
                "{exit:?}, closed: {closed}, completed: {completed}, cancelled: {cancelled}"
            );
        }
    }

    #[test]
    fn a_runner_that_must_recover_settles_only_once_recovered() {
        for (disposition, ended, recovered, settled) in [
            (Recover, true, false, false),
            (Recover, true, true, true),
            (Park, true, false, true),
            (Retain, true, false, true),
        ] {
            assert_eq!(
                zero_process_terminalized(disposition, ended, recovered),
                settled,
                "{disposition:?}, recovered: {recovered}"
            );
        }
    }
}
