use crate::{AdapterBatchJournal, PrepareRecovery, ProjectIntentAuthority, SendCoordinator};
use sage_acp_core::{ActiveTurnIntent, HarnessAdapter};

use super::{
    CompletedDriverParts, PrepareDriverTurnError, PrepareDriverTurnFailure, PreparedDriverTurn,
};
use crate::process_driver::HarnessProcess;

impl<H: HarnessProcess, J: AdapterBatchJournal> CompletedDriverParts<H, J> {
    pub(crate) async fn open_harness_turn<Auth: ProjectIntentAuthority>(
        self,
        coordinator: &SendCoordinator<Auth>,
        now_millis: i64,
    ) -> Result<PreparedDriverTurn<H, J>, Box<PrepareDriverTurnFailure<Self>>> {
        let Some(lease) = self.lease.as_ref() else {
            return Err(Box::new(PrepareDriverTurnFailure {
                parts: self,
                recovery: None,
                error: PrepareDriverTurnError::MissingLease,
            }));
        };
        let mode = self.completed.adapter.harness_turn_authority();
        let dispatch = match lease.open_harness_turn(coordinator, mode, now_millis).await {
            Ok(dispatch) => dispatch,
            Err(failure) => {
                let crate::PrepareFailure { error, recovery } = *failure;
                return Err(Box::new(PrepareDriverTurnFailure {
                    parts: self,
                    recovery,
                    error: PrepareDriverTurnError::Prepare(error),
                }));
            }
        };
        let active_turn = match ActiveTurnIntent::store_minted(dispatch.turn_id().clone()) {
            Ok(active_turn) => active_turn,
            Err(_) => {
                return Err(Box::new(PrepareDriverTurnFailure {
                    parts: self,
                    recovery: Some(PrepareRecovery::Committed(Box::new(dispatch))),
                    error: PrepareDriverTurnError::Identity,
                }));
            }
        };
        match self.rebind(|completed| completed.bind_harness_turn(active_turn)) {
            Ok(driver) => Ok(PreparedDriverTurn { driver, dispatch }),
            Err(failure) => Err(Box::new(PrepareDriverTurnFailure {
                parts: failure.driver,
                recovery: Some(PrepareRecovery::Committed(Box::new(dispatch))),
                error: PrepareDriverTurnError::Rebind(failure.error),
            })),
        }
    }
}
