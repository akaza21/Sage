use std::time::Duration;

use sage_acp_core::{QueueError, ReservedQueue};

use super::{ControlMessage, MailboxError};

#[derive(Clone, Copy)]
pub(in crate::process_driver) enum ReceiveMode {
    All,
    Control,
    WriteObservation,
}

impl super::DriverMailbox {
    pub(crate) fn close(&self) {
        let mut state = self.lock();
        state.closed = true;
        while let Some(message) = state.queue.pop() {
            message.reject_closed();
        }
        state.terminal_queued = false;
        self.ready.notify_all();
        self.space.notify_all();
    }

    pub(in crate::process_driver) fn diagnostic_state(&self) -> String {
        let state = self.lock();
        format!(
            "closed={} reader_terminal={} data={:?} control={:?}",
            state.closed,
            state.terminal_queued,
            state.queue.data_usage(),
            state.queue.control_usage(),
        )
    }

    pub(in crate::process_driver) fn queued_handoff_stdout(&self) -> Option<Vec<Vec<u8>>> {
        let state = self.lock();
        if state.terminal_queued || state.closed {
            return None;
        }
        let mut chunks = Vec::new();
        state
            .queue
            .all_items_match(|message| match message {
                ControlMessage::StdoutChunk(chunk) => {
                    chunks.push(chunk.clone());
                    true
                }
                _ => false,
            })
            .then_some(chunks)
    }

    pub(in crate::process_driver) fn wait_for_handoff_stdout(&self, patience: Duration) -> bool {
        let (state, _) = self
            .ready
            .wait_timeout_while(self.lock(), patience, |state| {
                !state.terminal_queued && !state.closed && state.queue.all_items_match(|_| false)
            })
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        matches!(
            state.queue.data_front(),
            Some(ControlMessage::StdoutChunk(_))
        )
    }

    pub(in crate::process_driver) fn pop_handoff_stdout(&self) -> Option<Vec<u8>> {
        let mut state = self.lock();
        if state.terminal_queued
            || state.closed
            || !state
                .queue
                .all_items_match(|message| matches!(message, ControlMessage::StdoutChunk(_)))
        {
            return None;
        }
        let Some(ControlMessage::StdoutChunk(chunk)) = state
            .queue
            .pop_data_if(|message| matches!(message, ControlMessage::StdoutChunk(_)))
        else {
            return None;
        };
        self.space.notify_all();
        Some(chunk)
    }
}

pub(super) fn pop_driver_message(
    queue: &mut ReservedQueue<ControlMessage>,
    mode: ReceiveMode,
) -> Option<ControlMessage> {
    if let Some(message) =
        queue.pop_control_if(|message| !matches!(message, ControlMessage::ProcessExit(_)))
    {
        return Some(message);
    }
    if matches!(mode, ReceiveMode::Control) {
        return None;
    }
    if matches!(mode, ReceiveMode::WriteObservation)
        && matches!(queue.data_front(), Some(ControlMessage::StdoutChunk(_)))
    {
        return None;
    }
    if let Some(message) =
        queue.pop_data_if(|message| matches!(message, ControlMessage::StdoutChunk(_)))
    {
        return Some(message);
    }
    if let Some(message) =
        queue.pop_control_if(|message| matches!(message, ControlMessage::ProcessExit(_)))
    {
        return Some(message);
    }
    queue.pop()
}

pub(super) fn map_queue(error: QueueError) -> MailboxError {
    match error {
        QueueError::CountCapacity
        | QueueError::ByteCapacity
        | QueueError::ControlItemTooLarge
        | QueueError::ReplyItemTooLarge => MailboxError::Full,
    }
}

pub(super) fn reader_chunk_limit() -> usize {
    8 * 1024
}
