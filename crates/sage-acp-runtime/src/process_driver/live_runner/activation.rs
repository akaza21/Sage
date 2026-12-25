use crate::{ActivationProcessDriver, RunnerProcessControl};

use super::WorkerState;
use crate::process_driver::{
    DriverMailbox, FirstTurnWorkerState, HarnessProcess, RunnerStartSubstep,
};

pub(super) struct ActivationCompletionFailure<H: HarnessProcess<Tree: RunnerProcessControl>> {
    pub(super) driver: ActivationProcessDriver<H>,
    pub(super) substep: RunnerStartSubstep,
}

pub(super) async fn complete<H: HarnessProcess<Tree: RunnerProcessControl>>(
    mut driver: ActivationProcessDriver<H>,
    mailbox: &DriverMailbox,
) -> Result<WorkerState<H>, Box<ActivationCompletionFailure<H>>> {
    if let Err(error) = driver.begin() {
        driver.log_startup_failure("live_runner.activation.begin", &error);
        return Err(Box::new(ActivationCompletionFailure {
            substep: driver.startup_step().into(),
            driver,
        }));
    }
    loop {
        if driver.completion_ready(mailbox) {
            return match driver.try_into_idle_parts(mailbox) {
                Ok(parts) => Ok(FirstTurnWorkerState::Idle(Box::new(parts))),
                Err(failure) => {
                    driver = failure.driver;
                    continue;
                }
            };
        }
        if let Err(error) = driver.run_next(mailbox).await {
            driver.log_startup_failure("live_runner.activation.run_next", &error);
            let substep = match error {
                crate::ActivationDriverError::TeardownRequired(
                    crate::TeardownCause::SessionNotFound,
                ) => RunnerStartSubstep::SessionNotFound,
                crate::ActivationDriverError::TeardownRequired(
                    crate::TeardownCause::SignInRequired,
                ) => RunnerStartSubstep::SignInRequired,
                _ => driver.startup_step().into(),
            };
            return Err(Box::new(ActivationCompletionFailure { substep, driver }));
        }
    }
}
