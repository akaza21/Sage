use super::*;

impl RuntimeSlot {
    pub(crate) fn recover_after_zero_process(
        &self,
        owner: &RuntimeOwner,
    ) -> Result<(), RuntimeSlotError> {
        let host = {
            let mut state = self.lock();
            if matches!(&*state, State::Empty) {
                return Ok(());
            }
            match state.held(owner)? {
                Phase::Recovery(host) => Arc::clone(host),
                Phase::StartingRecovery => {
                    self.vacate(state, owner);
                    return Ok(());
                }
                _ => return Err(RuntimeSlotError::Foreign),
            }
        };
        host.shutdown(RuntimeHost::close_deadline())
            .map_err(|_| RuntimeSlotError::Recovery)?;
        self.release_recovered(owner, &host)
            .map_err(|_| RuntimeSlotError::Foreign)
    }

    #[cfg(test)]
    pub(crate) fn recover_after_zero_process_fail_once_for_test(
        &self,
        owner: &RuntimeOwner,
        fail: &std::sync::atomic::AtomicBool,
    ) -> Result<(), RuntimeSlotError> {
        if fail.swap(false, std::sync::atomic::Ordering::AcqRel) {
            return Err(RuntimeSlotError::Recovery);
        }
        self.recover_after_zero_process(owner)
    }
}
