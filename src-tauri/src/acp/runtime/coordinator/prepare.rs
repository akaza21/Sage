use super::*;

pub(crate) struct PrepareFailure {
    pub(crate) error: CoordinatorError,
    pub(crate) recovery: Option<PrepareRecovery>,
}

pub(crate) enum PrepareRecovery {
    Ambiguous(AmbiguousTurnReservation),
    Committed(Box<ActiveDispatch>),
}

/// Retains an un-aborted [`TurnReservation`] after an ambiguous turn-open
/// outcome so scheduler capacity stays charged until explicit zero-process
/// recovery clears the slot.
pub(crate) struct AmbiguousTurnReservation {
    pub(super) reservation: Option<TurnReservation>,
    #[cfg(test)]
    pub(super) mutation: Box<StoreMutation>,
}

impl Drop for AmbiguousTurnReservation {
    fn drop(&mut self) {
        // Dropping without `abort_proven_absent` retains the reservation's
        // fail-closed invariant until authoritative zero-process recovery.
        drop(self.reservation.take());
    }
}

impl std::fmt::Debug for PrepareFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PrepareFailure")
            .field("error", &self.error)
            .field("recovery_retained", &self.recovery.is_some())
            .finish()
    }
}

impl PrepareRecovery {
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Ambiguous(_) => "ambiguous",
            Self::Committed(_) => "committed",
        }
    }

    pub(crate) fn release(self) {
        match self {
            Self::Ambiguous(mut reservation) => {
                drop(reservation.reservation.take());
            }
            Self::Committed(dispatch) => drop(dispatch),
        }
    }

    // The error owns the exact scheduler reservation/dispatch so callers cannot
    // accidentally release capacity while authoritative recovery is pending.
    #[cfg(test)]
    #[allow(clippy::result_large_err, reason = "Err returns owned recovery state")]
    pub(crate) fn committed_dispatch(self) -> Result<ActiveDispatch, Self> {
        match self {
            Self::Committed(dispatch) => Ok(*dispatch),
            recovery => Err(recovery),
        }
    }

    #[cfg(test)]
    pub(crate) fn ambiguous(&self) -> Option<&AmbiguousTurnReservation> {
        match self {
            Self::Ambiguous(reservation) => Some(reservation),
            Self::Committed(_) => None,
        }
    }
}

impl AmbiguousTurnReservation {
    #[cfg(test)]
    pub(crate) fn mutation(&self) -> &StoreMutation {
        &self.mutation
    }

    #[cfg(test)]
    pub(crate) fn abort_proven_absent(mut self) -> Result<(), CoordinatorError> {
        self.reservation
            .take()
            .expect("ambiguous turn reservation retained")
            .abort_before_durable_commit()?;
        Ok(())
    }
}

pub(super) fn prepare_failure(error: CoordinatorError) -> Box<PrepareFailure> {
    Box::new(PrepareFailure {
        error,
        recovery: None,
    })
}

impl<A: ProjectIntentAuthority> SendCoordinator<A> {
    /// Commits the one mutation that opens a reserved Turn and reads its
    /// result. An unknown commit or an unreadable result may have left the
    /// Turn durable, so the reservation stays with the failure for recovery;
    /// any other failure proves no Turn opened and releases it.
    pub(super) async fn open_reserved<T>(
        &self,
        reservation: TurnReservation,
        mutation: StoreMutation,
        now_millis: i64,
        one: fn(StoreCommit) -> Result<T, CoordinatorError>,
    ) -> Result<(TurnReservation, StoreMutation, T), Box<PrepareFailure>> {
        let ticket = match self.journal.enqueue_one(
            JournalLane::Data,
            mutation.clone(),
            deadline(now_millis, 30_000),
        ) {
            Ok(ticket) => ticket,
            Err(error) => return Err(released(reservation, error.into())),
        };
        match ticket.committed().await {
            Ok(commit) => match one(commit) {
                Ok(result) => Ok((reservation, mutation, result)),
                Err(error) => Err(self.ambiguous(reservation, mutation, error)),
            },
            Err(error @ JournalError::Store(crate::acp::store::StoreError::CommitUnknown)) => {
                Err(self.ambiguous(reservation, mutation, error.into()))
            }
            Err(error) => Err(released(reservation, error.into())),
        }
    }

    pub(super) fn ambiguous(
        &self,
        reservation: TurnReservation,
        mutation: StoreMutation,
        error: CoordinatorError,
    ) -> Box<PrepareFailure> {
        #[cfg(not(test))]
        let _ = &mutation;
        Box::new(PrepareFailure {
            error,
            recovery: Some(PrepareRecovery::Ambiguous(AmbiguousTurnReservation {
                reservation: Some(reservation),
                #[cfg(test)]
                mutation: Box::new(mutation),
            })),
        })
    }
}

pub(super) fn released(
    reservation: TurnReservation,
    error: CoordinatorError,
) -> Box<PrepareFailure> {
    match reservation.abort_before_durable_commit() {
        Ok(()) => prepare_failure(error),
        Err(scheduler) => prepare_failure(scheduler.into()),
    }
}

// The error tuple deliberately returns both single-owner values without an
// extra allocation so the caller can recover or release them exactly once.
#[allow(clippy::result_large_err, reason = "Err returns owned recovery state")]
pub(super) fn build_active_dispatch(
    reservation: TurnReservation,
    journal: &JournalHandle,
    publisher: &Arc<dyn ProjectionPublisher>,
    command: PrepareTurnCommand,
    prepared: &PreparedTurn,
) -> Result<ActiveDispatch, (TurnReservation, PrepareTurnCommand, SchedulerError)> {
    let lease = match reservation.bind_retained(prepared.turn_id.clone()) {
        Ok(lease) => lease,
        Err((reservation, error)) => return Err((reservation, command, error)),
    };
    Ok(ActiveDispatch {
        journal: journal.clone(),
        publisher: Arc::clone(publisher),
        lease: Some(lease),
        command: TurnMutationCommand {
            project_id: command.project_id,
            chat_id: command.chat_id,
            session_id: command.session_id,
            runtime_epoch: command.runtime_epoch,
            turn_id: prepared.turn_id.clone(),
            expected_revision: prepared.turn_revision,
            now_millis: command.now_millis,
        },
        accepted_state: sage_acp_protocol::lifecycle::TurnState::Queued,
        accepted_delivery: sage_acp_protocol::lifecycle::DeliveryState::NotWritten,
        accepted_projection_revision: prepared.projection_revision,
        projection_retry_pending: false,
        attempts: 0,
        commit_unknown_reconciliations: 0,
    })
}

pub(super) fn one_prepared(commit: StoreCommit) -> Result<PreparedTurn, CoordinatorError> {
    match commit.results.as_slice() {
        [StoreMutationResult::Prepared(prepared)]
            if commit.projection_revision == prepared.projection_revision =>
        {
            Ok(prepared.clone())
        }
        _ => Err(CoordinatorError::JournalProtocol),
    }
}

pub(super) fn publish(
    publisher: &Arc<dyn ProjectionPublisher>,
    project_id: &sage_acp_protocol::contract::SageProjectId,
    chat_id: &sage_acp_protocol::contract::SageChatId,
    session_id: &sage_acp_protocol::contract::SageAgentSessionId,
    projection_revision: sage_acp_protocol::contract::ProjectionRevision,
) -> Result<(), CoordinatorError> {
    let disposition = publisher.publish_committed(ProjectionChangedV1 {
        project_id: project_id.clone(),
        chat_id: chat_id.clone(),
        session_id: session_id.clone(),
        projection_revision,
        child_projection_epoch: 0,
    })?;
    if matches!(
        disposition,
        ProjectionPublishStatus::BootstrapRequired | ProjectionPublishStatus::RecoveryRequired
    ) {
        Err(CoordinatorError::BootstrapRequired)
    } else {
        Ok(())
    }
}
