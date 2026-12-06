use std::{sync::mpsc, time::Instant};

use super::{HostError, HostOutcome, HostReply};

pub struct TerminalNotification {
    pub(in crate::runtime::runtime_host) response: mpsc::Receiver<Result<HostReply, HostError>>,
    pub(in crate::runtime::runtime_host) deadline: Instant,
}

impl TerminalNotification {
    pub fn wait(self) -> Result<(), HostError> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        match self.response.recv_timeout(remaining) {
            Ok(Ok(HostReply::Outcome(HostOutcome::TurnTerminal))) => Ok(()),
            Ok(Ok(
                HostReply::Outcome(_)
                | HostReply::NativeRpc(_)
                | HostReply::Prepared(_)
                | HostReply::State(_),
            )) => Err(HostError::State),
            Ok(Err(error)) => Err(error),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(HostError::Deadline),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(HostError::Closed),
        }
    }
}

pub struct StartNotification {
    pub(in crate::runtime::runtime_host) response: mpsc::Receiver<Result<HostReply, HostError>>,
    pub(in crate::runtime::runtime_host) deadline: Instant,
}

impl StartNotification {
    pub fn settled(&self) -> Result<bool, HostError> {
        match self.response.try_recv() {
            Ok(Ok(HostReply::Outcome(HostOutcome::TurnStarted))) => Ok(true),
            Ok(Ok(_)) => Err(HostError::State),
            Ok(Err(error)) => Err(error),
            Err(mpsc::TryRecvError::Empty) if Instant::now() < self.deadline => Ok(false),
            Err(mpsc::TryRecvError::Empty) => Err(HostError::Deadline),
            Err(mpsc::TryRecvError::Disconnected) => Err(HostError::Closed),
        }
    }
}
