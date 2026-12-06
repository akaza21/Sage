use crate::{
    bindings::adapter::{AdapterCommand, EgressResolution, HarnessAdapter, ResourceMapper},
    core::host::ActiveTurnIntent,
};

use super::super::{
    AdapterPump, CompletedPumpParts, PumpHandoff, batch_journal::AdapterBatchJournal,
    error::AdapterPumpError,
};

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> CompletedPumpParts<A, J, R> {
    pub(crate) fn write_close_session(
        &mut self,
        transport: &mut impl super::super::EgressTransport,
    ) {
        let Ok(egress) = self.adapter.command(AdapterCommand::CloseSession) else {
            return;
        };
        let resolution = EgressResolution::from(transport.write(egress.frame()));
        let _ = self.adapter.resolve_egress(egress.into_token(), resolution);
    }

    pub(crate) fn bind_turn(
        self,
        active_turn: ActiveTurnIntent,
    ) -> PumpHandoff<AdapterPump<A, J, R>, Self> {
        if self.turn_started
            || !self.idle_decoder.is_frame_aligned()
            || self.adapter.config_pending()
        {
            return Err(Box::new((self, AdapterPumpError::Intent)));
        }
        self.rebind(active_turn)
    }

    pub(super) fn rebind(
        self,
        active_turn: ActiveTurnIntent,
    ) -> PumpHandoff<AdapterPump<A, J, R>, Self> {
        let intent = self.session_intent.clone().bind_turn(active_turn);
        let admission = match AdapterPump::<A, J, R>::admit(&intent) {
            Ok(admission) => admission,
            Err(error) => return Err(Box::new((self, error))),
        };
        let journal = match self.journal.try_rebind(intent.clone()) {
            Ok(journal) => journal,
            Err((journal, error)) => {
                return Err(Box::new((
                    Self {
                        journal,
                        adapter: self.adapter,
                        resources: self.resources,
                        publisher: self.publisher,
                        session_intent: self.session_intent,
                        terminal_cursor: self.terminal_cursor,
                        next_synthetic_item: self.next_synthetic_item,
                        idle_decoder: self.idle_decoder,
                        turn_started: self.turn_started,
                    },
                    AdapterPumpError::Journal(error),
                )));
            }
        };
        let next_synthetic_item = self.next_synthetic_item;
        let mut pump = AdapterPump::from_admission(
            self.adapter,
            journal,
            self.resources,
            self.publisher,
            intent,
            admission,
        );
        pump.next_synthetic_item = next_synthetic_item;
        pump.decoder_frame_aligned = self.idle_decoder.is_frame_aligned();
        pump.decoder = self.idle_decoder;
        Ok(pump)
    }
}
