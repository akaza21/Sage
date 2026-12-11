use sage_acp_protocol::contract::SageTurnId;
use sage_acp_store::SendObservation;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WriteFenceError {
    #[error("the write observation belongs to a stale or foreign Turn")]
    Intent,
    #[error("the write fence cannot accept this transition")]
    State,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Bound,
    AwaitingObservation,
    StdoutOpen,
    Terminal,
}

pub(super) struct WriteFence {
    turn_id: SageTurnId,
    phase: Phase,
}

impl WriteFence {
    pub(super) fn bound(turn_id: SageTurnId) -> Self {
        Self {
            turn_id,
            phase: Phase::Bound,
        }
    }

    pub(super) fn delivered(turn_id: SageTurnId) -> Self {
        Self {
            turn_id,
            phase: Phase::StdoutOpen,
        }
    }

    pub(super) fn begin_write(&mut self, turn_id: &SageTurnId) -> Result<(), WriteFenceError> {
        self.exact(turn_id)?;
        if self.phase != Phase::Bound {
            return Err(WriteFenceError::State);
        }
        self.phase = Phase::AwaitingObservation;
        Ok(())
    }

    pub(super) fn accept_observation(
        &mut self,
        turn_id: &SageTurnId,
        observation: SendObservation,
    ) -> Result<(), WriteFenceError> {
        self.exact(turn_id)?;
        if observation == SendObservation::ProcessLost
            && matches!(
                self.phase,
                Phase::Bound | Phase::AwaitingObservation | Phase::StdoutOpen
            )
        {
            self.phase = Phase::Terminal;
            return Ok(());
        }
        if self.phase != Phase::AwaitingObservation {
            return Err(WriteFenceError::State);
        }
        self.phase = match observation {
            SendObservation::ZeroBytes => Phase::Bound,
            SendObservation::CompleteBytes | SendObservation::Correlated => Phase::StdoutOpen,
            SendObservation::PossibleBytes | SendObservation::ProcessLost => Phase::Terminal,
        };
        Ok(())
    }

    pub(super) fn stdout_allowed(&self) -> bool {
        self.phase == Phase::StdoutOpen
    }

    pub(super) fn awaiting_observation(&self) -> bool {
        self.phase == Phase::AwaitingObservation
    }

    pub(super) fn ready_for_write(&self) -> bool {
        self.phase == Phase::Bound
    }

    pub(super) fn delivery_settled(&self) -> bool {
        matches!(self.phase, Phase::StdoutOpen | Phase::Terminal)
    }

    fn exact(&self, turn_id: &SageTurnId) -> Result<(), WriteFenceError> {
        if &self.turn_id == turn_id {
            Ok(())
        } else {
            Err(WriteFenceError::Intent)
        }
    }
}
