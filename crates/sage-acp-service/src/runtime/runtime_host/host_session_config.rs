use super::*;

const USER_COMMAND_ATTEMPTS: u32 = 4;
const USER_COMMAND_RETRY: std::time::Duration = std::time::Duration::from_millis(50);

pub(super) fn yield_to_background_read<T>(
    mut attempt: impl FnMut() -> Result<T, HostError>,
    mut wait: impl FnMut(),
) -> Result<T, HostError> {
    let mut remaining = USER_COMMAND_ATTEMPTS;
    loop {
        match attempt() {
            Err(HostError::State) if remaining > 1 => {
                remaining -= 1;
                wait();
            }
            result => return result,
        }
    }
}

fn dispatched_or_deadline(error: HostError) -> HostError {
    match error {
        HostError::NotDispatched => HostError::Deadline,
        error => error,
    }
}

impl RuntimeHost {
    pub fn native_rpc(
        &self,
        intent: sage_acp_core::goal::NativeRpcIntent,
    ) -> Result<sage_acp_core::goal::NativeRpcReply, HostError> {
        let background = matches!(
            intent.request,
            sage_acp_core::goal::NativeRpcRequest::Read(_)
        );
        let send = || {
            let _hold = self.hold_control()?;
            match self
                .submit(HostCommand::NativeRpc(intent.clone()))
                .map_err(dispatched_or_deadline)?
            {
                HostReply::NativeRpc(reply) => Ok(reply),
                _ => Err(HostError::State),
            }
        };
        if background {
            return send();
        }
        yield_to_background_read(send, || std::thread::sleep(USER_COMMAND_RETRY))
    }
    pub fn configure_session(
        &self,
        intent: sage_acp_protocol::session_config::ConfigIntent,
    ) -> Result<HostOutcome, HostError> {
        yield_to_background_read(
            || {
                let _hold = self.hold_control()?;
                self.outcome(HostCommand::ConfigureSession(intent.clone()))
                    .map_err(dispatched_or_deadline)
            },
            || std::thread::sleep(USER_COMMAND_RETRY),
        )
    }
    pub fn configure_session_next_turn(
        &self,
        intent: sage_acp_protocol::session_config::ConfigIntent,
    ) -> Result<HostOutcome, HostError> {
        yield_to_background_read(
            || {
                let _hold = self.hold_control()?;
                self.outcome(HostCommand::ConfigureNextTurn(intent.clone()))
                    .map_err(dispatched_or_deadline)
            },
            || std::thread::sleep(USER_COMMAND_RETRY),
        )
    }
    pub fn configure_session_until(
        &self,
        intent: sage_acp_protocol::session_config::ConfigIntent,
        deadline: std::time::Instant,
    ) -> Result<HostOutcome, HostError> {
        yield_to_background_read(
            || {
                let _hold = self.hold_control()?;
                self.outcome_until(HostCommand::ConfigureSession(intent.clone()), deadline)
            },
            || std::thread::sleep(USER_COMMAND_RETRY),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_user_command_waits_out_a_busy_slot_but_not_forever() {
        let mut calls = 0;
        let mut waits = 0;
        let result = yield_to_background_read(
            || {
                calls += 1;
                if calls < 3 {
                    Err(HostError::State)
                } else {
                    Ok(calls)
                }
            },
            || waits += 1,
        );
        assert_eq!(result, Ok(3));
        assert_eq!(waits, 2);

        let mut calls = 0;
        let refused: Result<(), _> = yield_to_background_read(
            || {
                calls += 1;
                Err(HostError::State)
            },
            || {},
        );
        assert_eq!(refused, Err(HostError::State));
        assert_eq!(calls, USER_COMMAND_ATTEMPTS);

        let mut calls = 0;
        let closed: Result<(), _> = yield_to_background_read(
            || {
                calls += 1;
                Err(HostError::Closed)
            },
            || {},
        );
        assert_eq!(closed, Err(HostError::Closed));
        assert_eq!(calls, 1);
    }
}
