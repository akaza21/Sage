use sage_acp_core::HarnessTurnAuthority;
use sage_acp_protocol::contract::{EntityRevision, SageTurnId};

use super::{prepare::prepare_failure, *};

impl<A: ProjectIntentAuthority> SendCoordinator<A> {
    pub async fn open_harness_turn(
        &self,
        tree: &TreeLease,
        mode: Option<HarnessTurnAuthority>,
        now_millis: i64,
    ) -> Result<ActiveDispatch, Box<PrepareFailure>> {
        let owner = tree.owner();
        let runs_in = |mode| self.authority.harness_turn_mode(owner) == Some(mode);
        let allowed = match mode {
            None => false,
            Some(HarnessTurnAuthority::Questions) => true,
            Some(HarnessTurnAuthority::SessionMode(mode)) => runs_in(mode),
            Some(HarnessTurnAuthority::ApprovedChangeFrom(mode)) => {
                runs_in(mode) && !self.authority.access_chosen_since_message(owner)
            }
            Some(HarnessTurnAuthority::Access(access)) => {
                access == SessionAccessMode::ReadOnly
                    || self.authority.harness_turn_access(owner) == Some(access)
            }
        };
        if !allowed {
            return Err(prepare_failure(CoordinatorError::Intent));
        }
        let command = TurnMutationCommand {
            owner: owner.clone(),
            turn_id: SageTurnId::new(),
            expected_revision: EntityRevision::ZERO,
            now_millis,
        };
        let reservation = tree
            .reserve_turn()
            .map_err(|error| prepare_failure(error.into()))?;
        let mutation = StoreMutation::OpenHarnessTurn(command.clone());
        let (reservation, opened) = self
            .open_reserved(reservation, &mutation, now_millis, one_opened)
            .await?;
        let accepted = AcceptedTurn {
            state: opened.state,
            delivery: opened.delivery_state,
            projection_revision: opened.projection_revision,
        };
        self.activate(reservation, mutation, command, accepted)
    }

    pub(crate) async fn notice_refused_harness_turn(
        &self,
        owner: &RuntimeOwner,
        now_millis: i64,
    ) -> Result<(), CoordinatorError> {
        let notice = crate::adapter_pump::refused_turn_notice()
            .map_err(|_| CoordinatorError::JournalProtocol)?;
        let mutation = StoreMutation::SessionNotice(sage_acp_store::SessionNoticeCommand {
            owner: owner.clone(),
            notice,
            now_millis,
        });
        let commit = commit(&self.journal, JournalLane::Control, mutation, now_millis).await?;
        match commit.results.as_slice() {
            [StoreMutationResult::Notice(revision)] if *revision == ProjectionRevision::ZERO => {
                Ok(())
            }
            [StoreMutationResult::Notice(revision)] => {
                publish(self.publisher.as_ref(), owner, *revision, TurnNotice::None)
            }
            _ => Err(CoordinatorError::JournalProtocol),
        }
    }
}

fn one_opened(commit: StoreCommit) -> Result<TurnMutation, CoordinatorError> {
    match commit.results.as_slice() {
        [StoreMutationResult::Turn(mutation)]
            if commit.projection_revision == mutation.projection_revision
                && mutation.disposition == MutationDisposition::Applied
                && mutation.state == TurnState::Running
                && mutation.delivery_state == DeliveryState::Correlated =>
        {
            Ok(mutation.clone())
        }
        _ => Err(CoordinatorError::JournalProtocol),
    }
}
