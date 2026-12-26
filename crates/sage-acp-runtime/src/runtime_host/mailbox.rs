use std::{
    sync::{Condvar, Mutex, mpsc::SyncSender},
    time::Instant,
};

use sage_acp_core::ReservedQueue;
use sage_core::limits::{LIMITS, PROMPT_INTENT_BYTES};
use sage_core::sync::lock;

use super::types::{Completion, HostCommand, HostError, HostReply};
use crate::deadline::monotonic_deadline_millis;

pub(super) type Reply = SyncSender<Result<HostReply, HostError>>;

pub(super) struct Envelope {
    pub(super) command: HostCommand,
    pub(super) reply: Reply,
    pub(super) deadline: Instant,
}

struct State {
    queue: ReservedQueue<Envelope>,
    config_completion: Option<Completion>,
    steer_completion: Option<Completion>,
    closed: bool,
}

pub(super) enum HostMessage {
    Command(Box<Envelope>),
    ConfigCompletion(Completion),
    SteerCompletion(Completion),
    OperationDeadline,
}

pub(super) struct HostMailbox {
    state: Mutex<State>,
    ready: Condvar,
}

impl HostMailbox {
    pub(super) fn new() -> Result<Self, HostError> {
        let queue = ReservedQueue::new(
            LIMITS.queues.runtime_tasks_per_session as usize,
            LIMITS.queues.journal_control_bytes_inside_total as usize,
            LIMITS.queues.egress_control_frames_inside_total as usize,
            LIMITS.queues.egress_control_bytes_inside_total as usize / 2,
        )
        .map_err(|_| HostError::Capacity)?
        .with_prompt_reserve(PROMPT_INTENT_BYTES);
        Ok(Self {
            state: Mutex::new(State {
                queue,
                config_completion: None,
                steer_completion: None,
                closed: false,
            }),
            ready: Condvar::new(),
        })
    }

    pub(super) fn try_push(&self, envelope: Envelope) -> Result<(), HostError> {
        if Instant::now() >= envelope.deadline {
            return Err(HostError::Deadline);
        }
        let bytes = envelope.command.actual_bytes();
        let control = envelope.command.is_control();
        let prompt = envelope.command.carries_prompt();
        let deadline_millis =
            monotonic_deadline_millis(envelope.deadline.saturating_duration_since(Instant::now()));
        let mut retained = Some(envelope);
        let mut state = self.lock();
        if state.closed {
            return Err(HostError::Closed);
        }
        let result = if control {
            state
                .queue
                .try_push_control_with(bytes, deadline_millis, || {
                    retained.take().expect("host envelope retained")
                })
        } else {
            let mut build = || retained.take().expect("host envelope retained");
            state
                .queue
                .try_push_data_with(bytes, &mut build)
                .or_else(|error| match prompt {
                    true => state.queue.try_push_prompt_with(bytes, &mut build),
                    false => Err(error),
                })
        };
        result.map_err(|_| HostError::Capacity)?;
        self.ready.notify_one();
        Ok(())
    }

    pub(super) fn complete_config(&self, completion: Completion) {
        self.complete(completion, |state| &mut state.config_completion);
    }

    pub(super) fn complete_steer(&self, completion: Completion) {
        self.complete(completion, |state| &mut state.steer_completion);
    }

    fn complete(
        &self,
        completion: Completion,
        slot: impl FnOnce(&mut State) -> &mut Option<Completion>,
    ) {
        let mut state = self.lock();
        if state.closed {
            return;
        }
        let slot = slot(&mut state);
        if slot
            .as_ref()
            .is_none_or(|retained| completion.id > retained.id)
        {
            *slot = Some(completion);
            self.ready.notify_one();
        }
    }

    pub(super) fn wait_next(&self, operation_deadline: Option<Instant>) -> Option<HostMessage> {
        loop {
            let expired = {
                let mut state = self.lock();
                loop {
                    if let Some(completion) = state.config_completion.take() {
                        return Some(HostMessage::ConfigCompletion(completion));
                    }
                    if let Some(completion) = state.steer_completion.take() {
                        return Some(HostMessage::SteerCompletion(completion));
                    }
                    match state.queue.pop() {
                        Some(envelope) if Instant::now() >= envelope.deadline => {
                            break Some(envelope);
                        }
                        Some(envelope) => return Some(HostMessage::Command(Box::new(envelope))),
                        None if state.closed => return None,
                        None => match operation_deadline {
                            Some(deadline) => {
                                let remaining = deadline.saturating_duration_since(Instant::now());
                                if remaining.is_zero() {
                                    return Some(HostMessage::OperationDeadline);
                                }
                                let (next, timeout) = self
                                    .ready
                                    .wait_timeout(state, remaining)
                                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                                state = next;
                                if timeout.timed_out()
                                    && state.config_completion.is_none()
                                    && state.steer_completion.is_none()
                                    && state.queue.data_usage().0 == 0
                                    && state.queue.control_usage().0 == 0
                                {
                                    return Some(HostMessage::OperationDeadline);
                                }
                            }
                            None => {
                                state = self
                                    .ready
                                    .wait(state)
                                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                            }
                        },
                    }
                }
            };
            if let Some(envelope) = expired {
                let _ = envelope.reply.try_send(Err(HostError::Deadline));
            }
        }
    }

    pub(super) fn close(&self) {
        let drained = {
            let mut state = self.lock();
            state.closed = true;
            state.config_completion = None;
            let mut drained = Vec::new();
            while let Some(envelope) = state.queue.pop() {
                drained.push(envelope);
            }
            self.ready.notify_all();
            drained
        };
        for envelope in drained {
            let _ = envelope.reply.try_send(Err(HostError::Closed));
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        lock(&self.state)
    }
}
