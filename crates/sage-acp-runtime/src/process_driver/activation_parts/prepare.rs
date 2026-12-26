use super::*;
use crate::HarnessProcess;
use crate::process_driver::prepare_turn::{PrepareTurnFailure, TurnStart, prepare};

impl<H: HarnessProcess> CompletedActivationDriverParts<H> {
    pub(crate) async fn prepare_first_turn<Auth: ProjectIntentAuthority>(
        self,
        coordinator: &SendCoordinator<Auth>,
        start: TurnStart,
    ) -> Result<PreparedActivationTurn<H>, Box<PrepareTurnFailure<Self>>> {
        let authority = self.parts.adapter.harness_turn_authority();
        match prepare(self.parts.journal().lease(), coordinator, authority, start).await {
            Ok((dispatch, active_turn)) => Ok(PreparedActivationTurn {
                parts: self,
                dispatch,
                active_turn,
            }),
            Err((recovery, error)) => Err(Box::new(PrepareTurnFailure {
                parts: self,
                recovery,
                error,
            })),
        }
    }
}

impl<H: HarnessProcess> PreparedActivationTurn<H> {
    pub fn bind_driver(
        mut self,
        journal: JournalHandle,
        publisher: Arc<dyn ProjectionPublisher>,
    ) -> FirstTurnDriverResult<H> {
        while self.parts.parts.turn_started() {
            let result = self
                .parts
                .parts
                .decline_started_turn(&mut self.parts.transport)
                .and_then(|()| self.parts.accept_idle_stdout_chunk(&[]));
            if let Err(error) = result {
                return Err(FirstTurnBindFailure::retained(
                    "bind-decline-started-turn",
                    self,
                    FirstTurnBindError::Pump(error),
                ));
            }
        }
        self.bind_driver_for(journal, publisher, false)
    }

    pub(crate) fn bind_harness_driver(
        self,
        journal: JournalHandle,
        publisher: Arc<dyn ProjectionPublisher>,
    ) -> FirstTurnDriverResult<H> {
        self.bind_driver_for(journal, publisher, true)
    }
}
