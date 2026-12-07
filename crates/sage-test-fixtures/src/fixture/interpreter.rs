use serde_json::Value;

use sage_core::limits::LIMITS;

use super::cases::FixtureInvocation;
use super::step_spec::field_str;
pub(super) use super::step_spec::{StepOwner, classify};
use super::{FixtureError, process_ops, wire};

pub(super) fn execute(invocation: FixtureInvocation) -> Result<i32, FixtureError> {
    let steps: Vec<Value> =
        serde_json::from_str(invocation.steps_json).map_err(|_| FixtureError::InvalidArguments)?;
    if steps.len() as u64 > LIMITS.fixture.steps_per_case {
        return Err(FixtureError::InstructionLimit);
    }
    let mut exit_code = 0_i32;
    let mut process_state = process_ops::ProcessState::new();
    let mut wire_state = wire::WireState::launched(&invocation.harness_args)?;
    for step in &steps {
        let op = field_str(step, "op")?;
        match classify(op)? {
            StepOwner::Process => process_ops::execute(
                step,
                invocation.case_id,
                invocation.seed,
                &mut exit_code,
                &mut process_state,
            )?,
            StepOwner::Wire => wire::execute(step, invocation.seed, &mut wire_state)?,
            StepOwner::HostOracle => return Err(FixtureError::HostOracleRequired),
        }
    }
    Ok(exit_code)
}
