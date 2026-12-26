use super::super::types::{
    HostCloseIntent, HostError, HostOutcome, HostState, Pending, RuntimeEngine,
};
use super::{Actor, admit};

impl<E: RuntimeEngine> Actor<E> {
    pub(super) fn begin_close(
        &mut self,
        intent: &HostCloseIntent,
    ) -> Result<HostOutcome, HostError> {
        admit(self.is_live(&intent.command.owner))?;
        if let Err(error) = self.engine.begin_close(intent) {
            let refused = self.settle_failure(&error, self.state);
            self.pending_close = (!refused).then(|| Pending::new(intent, false));
            return Err(error);
        }
        self.pending_close = Some(Pending::new(intent, true));
        self.state = HostState::Draining;
        Ok(HostOutcome::CloseStarted)
    }

    pub(super) fn finish_close(
        &mut self,
        intent: &HostCloseIntent,
    ) -> Result<HostOutcome, HostError> {
        let begun = self
            .pending_close
            .as_ref()
            .is_some_and(|pending| pending.begun && pending.intent == *intent);
        admit(self.state == HostState::Draining && begun)?;
        self.engine
            .converge_zero(intent)
            .and_then(|()| self.engine.finalize_close(intent))
            .inspect_err(|_| self.state = HostState::Recovery)?;
        self.end_session(HostState::Cold);
        Ok(HostOutcome::Closed)
    }

    pub(super) fn recover_close(
        &mut self,
        intent: &HostCloseIntent,
    ) -> Result<HostOutcome, HostError> {
        let pending = self
            .pending_close
            .as_mut()
            .filter(|pending| self.state == HostState::Recovery && pending.intent == *intent)
            .ok_or(HostError::Intent)?;
        if !pending.begun {
            self.engine.begin_close(intent)?;
            pending.begun = true;
        }
        self.state = HostState::Draining;
        self.finish_close(intent)
    }
}
