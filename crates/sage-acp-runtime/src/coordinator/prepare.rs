use super::*;

pub struct PrepareFailure {
    pub error: CoordinatorError,
    pub recovery: Option<PrepareRecovery>,
}

pub enum PrepareRecovery {
    Ambiguous(AmbiguousTurnReservation),
    Committed(Box<ActiveDispatch>),
}

pub struct AmbiguousTurnReservation {
    _reservation: TurnReservation,
    #[cfg(test)]
    mutation: Box<StoreMutation>,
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
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Ambiguous(_) => "ambiguous",
            Self::Committed(_) => "committed",
        }
    }

    #[cfg(test)]
    pub(crate) fn committed_dispatch(self) -> Result<ActiveDispatch, Self> {
        match self {
            Self::Committed(dispatch) => Ok(*dispatch),
            recovery => Err(recovery),
        }
    }

    #[cfg(test)]
    pub fn ambiguous(&self) -> Option<&AmbiguousTurnReservation> {
        match self {
            Self::Ambiguous(reservation) => Some(reservation),
            Self::Committed(_) => None,
        }
    }
}

impl AmbiguousTurnReservation {
    #[cfg(test)]
    pub fn mutation(&self) -> &StoreMutation {
        &self.mutation
    }

    #[cfg(test)]
    pub(crate) fn abort_proven_absent(self) -> Result<(), SchedulerError> {
        self._reservation.abort_before_durable_commit()
    }
}

pub(super) fn prepare_failure(error: CoordinatorError) -> Box<PrepareFailure> {
    Box::new(PrepareFailure {
        error,
        recovery: None,
    })
}

impl<A: ProjectIntentAuthority> SendCoordinator<A> {
    pub(super) async fn open_reserved<T>(
        &self,
        reservation: TurnReservation,
        mutation: &StoreMutation,
        now_millis: i64,
        one: fn(StoreCommit) -> Result<T, CoordinatorError>,
    ) -> Result<(TurnReservation, T), Box<PrepareFailure>> {
        let error = match commit(
            &self.journal,
            JournalLane::Data,
            mutation.clone(),
            now_millis,
        )
        .await
        {
            Ok(commit) => match one(commit) {
                Ok(result) => return Ok((reservation, result)),
                Err(error) => error,
            },
            Err(error @ JournalError::Store(sage_acp_store::StoreError::CommitUnknown)) => {
                error.into()
            }
            Err(error) => {
                let released = reservation.abort_before_durable_commit();
                return Err(prepare_failure(
                    released.map_or_else(Into::into, |()| error.into()),
                ));
            }
        };
        Err(ambiguous(reservation, mutation.clone(), error))
    }

    pub(super) fn activate(
        &self,
        reservation: TurnReservation,
        mutation: StoreMutation,
        command: TurnMutationCommand,
        accepted: AcceptedTurn,
    ) -> Result<ActiveDispatch, Box<PrepareFailure>> {
        let lease = match reservation.bind_retained(command.turn_id.clone()) {
            Ok(lease) => lease,
            Err((reservation, error)) => {
                return Err(ambiguous(reservation, mutation, error.into()));
            }
        };
        let active = ActiveDispatch {
            journal: self.journal.clone(),
            publisher: Arc::clone(&self.publisher),
            lease: Some(lease),
            command,
            accepted,
            projection_retry_pending: false,
            attempts: 0,
            commit_unknown_reconciliations: 0,
        };
        match active.publish(TurnNotice::None) {
            Ok(()) => Ok(active),
            Err(error) => Err(Box::new(PrepareFailure {
                error,
                recovery: Some(PrepareRecovery::Committed(Box::new(active))),
            })),
        }
    }
}

fn ambiguous(
    reservation: TurnReservation,
    mutation: StoreMutation,
    error: CoordinatorError,
) -> Box<PrepareFailure> {
    #[cfg(not(test))]
    drop(mutation);
    Box::new(PrepareFailure {
        error,
        recovery: Some(PrepareRecovery::Ambiguous(AmbiguousTurnReservation {
            _reservation: reservation,
            #[cfg(test)]
            mutation: Box::new(mutation),
        })),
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
