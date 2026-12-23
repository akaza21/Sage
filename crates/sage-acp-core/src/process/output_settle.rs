use std::time::{Duration, Instant};

use sage_process::error::LaunchError;

const OUTPUT_SETTLE: Duration = Duration::from_millis(500);

pub fn output_settle_deadline(deadline: Instant) -> Instant {
    deadline.min(Instant::now() + OUTPUT_SETTLE)
}

pub(crate) fn settle_output_before(
    deadline: Instant,
    drain: impl FnOnce(Instant) -> Result<(), LaunchError>,
) -> Result<(), LaunchError> {
    match drain(output_settle_deadline(deadline)) {
        Err(LaunchError::Deadline) => Ok(()),
        settled => settled,
    }
}
