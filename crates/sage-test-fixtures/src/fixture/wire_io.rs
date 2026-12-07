use std::io::{Read, Write};

use serde_json::Value;

use sage_core::limits::LIMITS;

use super::super::FixtureError;
use super::{WireState, write_stdout};

pub(super) const FORK_THREAD_ID: &str = "fixture-fork-session-1";

pub(super) fn read_json_line(
    input: &mut impl Read,
    state: &WireState,
) -> Result<Option<Value>, FixtureError> {
    if !state.stdin_open {
        return Err(FixtureError::InvalidArguments);
    }
    let mut bytes = Vec::new();
    let mut byte = [0_u8; 1];
    loop {
        let read = input.read(&mut byte).map_err(|_| FixtureError::Io)?;
        if read == 0 {
            return Ok(None);
        }
        if byte[0] == b'\n' {
            return serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|_| FixtureError::InvalidArguments);
        }
        if bytes.len() as u64 >= LIMITS.wire.frame_bytes {
            return Err(FixtureError::ExpandedLimit);
        }
        bytes.push(byte[0]);
    }
}

pub(super) fn emit_json(
    output: &mut impl Write,
    state: &mut WireState,
    value: &Value,
) -> Result<(), FixtureError> {
    let mut bytes = serde_json::to_vec(value).map_err(|_| FixtureError::InvalidArguments)?;
    bytes.push(b'\n');
    write_stdout(output, state, &bytes, false)?;
    output.flush().map_err(|_| FixtureError::Io)
}
