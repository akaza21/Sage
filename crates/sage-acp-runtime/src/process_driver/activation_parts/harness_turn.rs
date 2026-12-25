use super::*;
use crate::HarnessProcess;
use sage_acp_core::HarnessAdapter;

impl<H: HarnessProcess> CompletedActivationDriverParts<H> {
    pub(crate) async fn prepare_first_harness_turn<Auth: ProjectIntentAuthority>(
        self,
        coordinator: &SendCoordinator<Auth>,
        now_millis: i64,
    ) -> Result<PreparedActivationTurn<H>, Box<PrepareActivationTurnFailure<Self>>> {
        let mode = self.parts.adapter.harness_turn_authority();
        let dispatch = match self
            .parts
            .journal()
            .lease()
            .open_harness_turn(coordinator, mode, now_millis)
            .await
        {
            Ok(dispatch) => dispatch,
            Err(failure) => {
                return Err(Box::new(PrepareActivationTurnFailure {
                    parts: self,
                    recovery: failure.recovery,
                    error: PrepareActivationTurnError::Prepare(failure.error),
                }));
            }
        };
        let active_turn = match ActiveTurnIntent::store_minted(dispatch.turn_id().clone()) {
            Ok(turn) => turn,
            Err(_) => {
                return Err(Box::new(PrepareActivationTurnFailure {
                    parts: self,
                    recovery: Some(PrepareRecovery::Committed(Box::new(dispatch))),
                    error: PrepareActivationTurnError::Identity,
                }));
            }
        };
        Ok(PreparedActivationTurn {
            parts: self,
            dispatch,
            active_turn,
        })
    }
}
