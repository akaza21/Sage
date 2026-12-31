use std::sync::Arc;

use sage_core::sync::lock;

use super::{
    JournalError, JournalLane, Queue, control_byte_limit, control_count_limit, data_byte_limit,
    data_count_limit, lane_name,
};

#[derive(Debug)]
pub(super) struct Reservation {
    pub(super) queue: Arc<Queue>,
    pub(super) lane: JournalLane,
    pub(super) bytes: usize,
    released: bool,
}

impl Reservation {
    pub(super) fn acquire(queue: Arc<Queue>, lane: JournalLane) -> Result<Self, JournalError> {
        let mut state = lock(&queue.state);
        if state.closed {
            return Err(JournalError::Closed);
        }
        let (count, limit) = match lane {
            JournalLane::Data => (state.data_count, data_count_limit()),
            JournalLane::Control => (state.control_count, control_count_limit()),
        };
        if count >= limit {
            return Err(JournalError::Capacity {
                lane: lane_name(lane),
            });
        }
        match lane {
            JournalLane::Data => state.data_count += 1,
            JournalLane::Control => state.control_count += 1,
        }
        drop(state);
        Ok(Self {
            queue,
            lane,
            bytes: 0,
            released: false,
        })
    }

    pub(super) fn reserve_bytes(&mut self, added: usize) -> Result<(), JournalError> {
        let mut state = lock(&self.queue.state);
        let (retained, limit) = match self.lane {
            JournalLane::Data => (state.data_bytes, data_byte_limit()),
            JournalLane::Control => (state.control_bytes, control_byte_limit()),
        };
        if retained.checked_add(added).is_none_or(|next| next > limit) {
            return Err(JournalError::Capacity {
                lane: lane_name(self.lane),
            });
        }
        match self.lane {
            JournalLane::Data => state.data_bytes += added,
            JournalLane::Control => state.control_bytes += added,
        }
        self.bytes += added;
        Ok(())
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if self.released {
            return;
        }
        let mut state = lock(&self.queue.state);
        match self.lane {
            JournalLane::Data => {
                state.data_count = state.data_count.saturating_sub(1);
                state.data_bytes = state.data_bytes.saturating_sub(self.bytes);
            }
            JournalLane::Control => {
                state.control_count = state.control_count.saturating_sub(1);
                state.control_bytes = state.control_bytes.saturating_sub(self.bytes);
            }
        }
        self.released = true;
    }
}
