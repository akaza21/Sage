use super::{AdapterError, TerminalOutcome};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum TurnPhase {
    #[default]
    Reserved,
    AwaitingAcknowledgment,
    AwaitingModel,
    ModelRunning,
    ModelEnded,
    Settled(TerminalOutcome),
}

#[derive(Debug, Default)]
pub(super) struct TurnLifecycle {
    pub(super) phase: TurnPhase,
    command: bool,
    prompt_failed: bool,
    pending_aborts: u8,
    abort_accepted: bool,
}

impl TurnLifecycle {
    pub(super) fn new(command: bool) -> Self {
        Self {
            command,
            ..Self::default()
        }
    }

    pub(super) fn is_command(&self) -> bool {
        self.command
    }

    pub(super) fn written(&mut self) -> Result<(), AdapterError> {
        if self.phase != TurnPhase::Reserved {
            return Err(AdapterError::Correlation);
        }
        self.phase = if self.command {
            TurnPhase::AwaitingModel
        } else {
            TurnPhase::AwaitingAcknowledgment
        };
        Ok(())
    }

    pub(super) fn acknowledged(
        &mut self,
        success: bool,
        handled: bool,
    ) -> Result<bool, AdapterError> {
        let resolved_without_model = match self.phase {
            TurnPhase::Reserved | TurnPhase::AwaitingAcknowledgment if !self.command => {
                self.phase = TurnPhase::AwaitingModel;
                handled || !success
            }
            TurnPhase::AwaitingModel if self.command => true,
            TurnPhase::ModelRunning | TurnPhase::ModelEnded if self.command => false,
            _ => return Err(AdapterError::EventSequence),
        };
        self.prompt_failed |= !success;
        Ok(resolved_without_model)
    }

    pub(super) fn start_model(&mut self) -> Result<(), AdapterError> {
        if !matches!(self.phase, TurnPhase::AwaitingModel | TurnPhase::ModelEnded) {
            return Err(AdapterError::EventSequence);
        }
        self.phase = TurnPhase::ModelRunning;
        Ok(())
    }

    pub(super) fn end_model(&mut self) -> Result<bool, AdapterError> {
        match self.phase {
            TurnPhase::ModelEnded => Ok(false),
            TurnPhase::ModelRunning => {
                self.phase = TurnPhase::ModelEnded;
                Ok(true)
            }
            _ => Err(AdapterError::EventSequence),
        }
    }

    pub(super) fn terminal(&self) -> Option<TerminalOutcome> {
        match self.phase {
            TurnPhase::Settled(outcome) => Some(outcome),
            _ => None,
        }
    }

    pub(super) fn settle(
        &mut self,
        incoming: TerminalOutcome,
    ) -> Result<Option<TerminalOutcome>, AdapterError> {
        let outcome = self.outcome(incoming);
        match self.terminal() {
            Some(current) if current == outcome => Ok(None),
            Some(_) => Err(AdapterError::TerminalConflict),
            None => {
                self.phase = TurnPhase::Settled(outcome);
                Ok(Some(outcome))
            }
        }
    }

    pub(super) fn request_abort(&mut self) {
        self.pending_aborts += 1;
    }

    pub(super) fn resolve_abort(&mut self, accepted: bool) {
        self.pending_aborts -= 1;
        self.abort_accepted |= accepted;
    }

    pub(super) fn stopping(&self) -> bool {
        self.abort_accepted || self.pending_aborts > 0
    }

    fn outcome(&self, incoming: TerminalOutcome) -> TerminalOutcome {
        if self.stopping() {
            TerminalOutcome::Cancelled
        } else if self.prompt_failed {
            TerminalOutcome::Failed
        } else {
            incoming
        }
    }
}
