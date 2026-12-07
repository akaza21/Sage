use std::collections::VecDeque;

#[cfg(any(test, feature = "test-support"))]
use sage_core::limits::LIMITS;

#[cfg(any(test, feature = "test-support"))]
use super::OutboundFrame;

const CONTROL_MESSAGE_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueError {
    CountCapacity,
    ByteCapacity,
    ControlItemTooLarge,
    SequenceCapacity,
}

/// FIFO entries with an optional reserve: one large item (a prompt frame)
/// that has its own byte allowance beside `byte_limit`, so ordinary items can
/// never crowd it out and it never crowds them out.
pub(crate) struct BoundedQueue<T> {
    entries: VecDeque<(T, usize, bool)>,
    count_limit: usize,
    byte_limit: usize,
    retained_bytes: usize,
    reserve_limit: usize,
    reserved_bytes: usize,
}

impl<T> BoundedQueue<T> {
    pub(crate) fn new(count_limit: usize, byte_limit: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            count_limit,
            byte_limit,
            retained_bytes: 0,
            reserve_limit: 0,
            reserved_bytes: 0,
        }
    }

    fn reserved_count(&self) -> usize {
        usize::from(self.reserved_bytes > 0)
    }

    pub(crate) fn try_push_with(
        &mut self,
        bytes: usize,
        build: impl FnOnce() -> T,
    ) -> Result<(), QueueError> {
        if self.entries.len() - self.reserved_count() >= self.count_limit {
            return Err(QueueError::CountCapacity);
        }
        let next_bytes = (self.retained_bytes - self.reserved_bytes)
            .checked_add(bytes)
            .ok_or(QueueError::ByteCapacity)?;
        if next_bytes > self.byte_limit {
            return Err(QueueError::ByteCapacity);
        }
        self.push(bytes, false, build)
    }

    pub(crate) fn try_push_reserved_with(
        &mut self,
        bytes: usize,
        build: impl FnOnce() -> T,
    ) -> Result<(), QueueError> {
        if self.reserved_bytes > 0 || bytes == 0 {
            return Err(QueueError::CountCapacity);
        }
        if bytes > self.reserve_limit {
            return Err(QueueError::ByteCapacity);
        }
        self.push(bytes, true, build)
    }

    fn push(
        &mut self,
        bytes: usize,
        reserved: bool,
        build: impl FnOnce() -> T,
    ) -> Result<(), QueueError> {
        // Reserve storage before constructing the retained item. `reserve_exact`
        // prevents an eager allocation proportional to the configured limit.
        self.entries
            .try_reserve_exact(1)
            .map_err(|_| QueueError::ByteCapacity)?;
        let item = build();
        self.entries.push_back((item, bytes, reserved));
        self.retained_bytes += bytes;
        if reserved {
            self.reserved_bytes = bytes;
        }
        Ok(())
    }

    pub(crate) fn pop(&mut self) -> Option<T> {
        let (item, bytes, reserved) = self.entries.pop_front()?;
        self.retained_bytes -= bytes;
        if reserved {
            self.reserved_bytes = 0;
        }
        Some(item)
    }

    fn front(&self) -> Option<&T> {
        self.entries.front().map(|(item, _, _)| item)
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        self.retained_bytes
    }

    #[cfg(test)]
    pub(super) fn allocated_capacity(&self) -> usize {
        self.entries.capacity()
    }
}

struct ControlEntry<T> {
    item: T,
    reserved: bool,
    bytes: usize,
    deadline_ms: u64,
    sequence: u64,
}

/// A non-borrowing data/control queue. Control capacity is reserved *inside*
/// total capacity and is always selected before the next data item.
pub struct ReservedQueue<T> {
    data: BoundedQueue<T>,
    control: VecDeque<ControlEntry<T>>,
    control_count_limit: usize,
    control_reserve: usize,
    reserved_in_use: usize,
    control_byte_limit: usize,
    control_bytes: usize,
    next_sequence: u64,
}

impl<T> ReservedQueue<T> {
    pub fn new(
        total_count: usize,
        total_bytes: usize,
        control_count: usize,
        control_bytes: usize,
    ) -> Result<Self, QueueError> {
        let data_count = total_count
            .checked_sub(control_count)
            .ok_or(QueueError::CountCapacity)?;
        let data_bytes = total_bytes
            .checked_sub(control_bytes)
            .ok_or(QueueError::ByteCapacity)?;
        Ok(Self {
            data: BoundedQueue::new(data_count, data_bytes),
            control: VecDeque::new(),
            control_count_limit: control_count,
            control_reserve: 0,
            reserved_in_use: 0,
            control_byte_limit: control_bytes,
            control_bytes: 0,
            next_sequence: 0,
        })
    }

    pub fn try_push_data_with(
        &mut self,
        bytes: usize,
        build: impl FnOnce() -> T,
    ) -> Result<(), QueueError> {
        self.data.try_push_with(bytes, build)
    }

    pub fn with_prompt_reserve(mut self, bytes: usize) -> Self {
        self.data.reserve_limit = bytes;
        self
    }

    pub fn try_push_prompt_with(
        &mut self,
        bytes: usize,
        build: impl FnOnce() -> T,
    ) -> Result<(), QueueError> {
        self.data.try_push_reserved_with(bytes, build)
    }

    pub fn with_control_reserve(mut self, count: usize) -> Self {
        self.control_reserve = count.min(self.control_count_limit);
        self
    }

    pub fn try_push_control_with(
        &mut self,
        bytes: usize,
        deadline_ms: u64,
        build: impl FnOnce() -> T,
    ) -> Result<(), QueueError> {
        let ordinary = self.control.len() - self.reserved_in_use;
        if ordinary >= self.control_count_limit - self.control_reserve {
            return Err(QueueError::CountCapacity);
        }
        self.push_control(bytes, deadline_ms, false, build)
    }

    pub fn try_push_reserved_control_with(
        &mut self,
        bytes: usize,
        deadline_ms: u64,
        build: impl FnOnce() -> T,
    ) -> Result<(), QueueError> {
        self.push_control(bytes, deadline_ms, true, build)
    }

    fn push_control(
        &mut self,
        bytes: usize,
        deadline_ms: u64,
        reserved: bool,
        build: impl FnOnce() -> T,
    ) -> Result<(), QueueError> {
        if bytes > CONTROL_MESSAGE_BYTES {
            return Err(QueueError::ControlItemTooLarge);
        }
        if self.control.len() >= self.control_count_limit {
            return Err(QueueError::CountCapacity);
        }
        let next_bytes = self
            .control_bytes
            .checked_add(bytes)
            .ok_or(QueueError::ByteCapacity)?;
        if next_bytes > self.control_byte_limit {
            return Err(QueueError::ByteCapacity);
        }
        let sequence = self.next_sequence;
        let next_sequence = self
            .next_sequence
            .checked_add(1)
            .ok_or(QueueError::SequenceCapacity)?;
        self.control
            .try_reserve_exact(1)
            .map_err(|_| QueueError::ByteCapacity)?;
        let item = build();
        self.control.push_back(ControlEntry {
            item,
            reserved,
            bytes,
            deadline_ms,
            sequence,
        });
        self.next_sequence = next_sequence;
        self.control_bytes = next_bytes;
        self.reserved_in_use += usize::from(reserved);
        Ok(())
    }

    pub fn pop(&mut self) -> Option<T> {
        self.pop_control().or_else(|| self.data.pop())
    }

    /// Selects only the highest-priority control item, leaving queued data in
    /// place. Process drivers use this between decoded frames so cancellation
    /// cannot be delayed by the remainder of an already-read data chunk.
    pub(crate) fn pop_control(&mut self) -> Option<T> {
        let index = self
            .control
            .iter()
            .enumerate()
            .min_by_key(|(_, entry)| (entry.deadline_ms, entry.sequence))
            .map(|(index, _)| index)?;
        let entry = self.control.remove(index)?;
        self.control_bytes -= entry.bytes;
        self.reserved_in_use -= usize::from(entry.reserved);
        Some(entry.item)
    }

    pub fn pop_control_if(&mut self, mut pred: impl FnMut(&T) -> bool) -> Option<T> {
        let index = self
            .control
            .iter()
            .enumerate()
            .filter(|(_, entry)| pred(&entry.item))
            .min_by_key(|(_, entry)| (entry.deadline_ms, entry.sequence))
            .map(|(index, _)| index)?;
        let entry = self.control.remove(index)?;
        self.control_bytes -= entry.bytes;
        self.reserved_in_use -= usize::from(entry.reserved);
        Some(entry.item)
    }

    pub fn pop_data_if(&mut self, pred: impl FnOnce(&T) -> bool) -> Option<T> {
        if !self.data.front().is_some_and(pred) {
            return None;
        }
        self.data.pop()
    }

    pub fn data_front(&self) -> Option<&T> {
        self.data.front()
    }

    pub fn data_usage(&self) -> (usize, usize) {
        (self.data.len(), self.data.retained_bytes())
    }

    pub fn control_usage(&self) -> (usize, usize) {
        (self.control.len(), self.control_bytes)
    }

    pub fn all_items_match(&self, mut predicate: impl FnMut(&T) -> bool) -> bool {
        self.data.entries.iter().all(|(item, _, _)| predicate(item))
            && self.control.iter().all(|entry| predicate(&entry.item))
    }

    #[cfg(test)]
    pub(super) fn allocated_capacities(&self) -> (usize, usize) {
        (self.data.allocated_capacity(), self.control.capacity())
    }
}

/// The fixture host's bounded outbound queue for adapter payloads. Capacity
/// counts each frame's newline delimiter, so retained wire bytes cannot exceed
/// the frozen egress ceiling.
#[cfg(any(test, feature = "test-support"))]
pub struct EgressQueue {
    frames: ReservedQueue<OutboundFrame>,
}

#[cfg(any(test, feature = "test-support"))]
impl EgressQueue {
    pub fn new() -> Result<Self, QueueError> {
        Self::with_limits(
            LIMITS.queues.egress_frames as usize,
            LIMITS.queues.egress_bytes as usize,
            LIMITS.queues.egress_control_frames_inside_total as usize,
            LIMITS.queues.egress_control_bytes_inside_total as usize,
        )
    }

    fn with_limits(
        total_count: usize,
        total_bytes: usize,
        control_count: usize,
        control_bytes: usize,
    ) -> Result<Self, QueueError> {
        Ok(Self {
            frames: ReservedQueue::new(total_count, total_bytes, control_count, control_bytes)?,
        })
    }

    pub fn try_push_data(&mut self, frame: OutboundFrame) -> Result<(), QueueError> {
        let bytes = frame.wire_len();
        self.frames.try_push_data_with(bytes, || frame)
    }

    pub fn try_push_control(
        &mut self,
        frame: OutboundFrame,
        deadline_ms: u64,
    ) -> Result<(), QueueError> {
        let bytes = frame.wire_len();
        self.frames
            .try_push_control_with(bytes, deadline_ms, || frame)
    }

    pub fn pop(&mut self) -> Option<OutboundFrame> {
        self.frames.pop()
    }
}

#[cfg(test)]
mod egress_frame_tests {
    use super::*;

    #[test]
    fn wire_delimiter_is_reserved_inside_the_byte_ceiling() {
        let mut queue = EgressQueue::with_limits(2, 4, 0, 0).unwrap();
        queue
            .try_push_data(OutboundFrame::new(b"{}".to_vec()).unwrap())
            .unwrap();
        assert_eq!(
            queue.try_push_data(OutboundFrame::new(b"x".to_vec()).unwrap()),
            Err(QueueError::ByteCapacity)
        );
        assert_eq!(queue.pop().unwrap().wire_len(), 3);
    }
}
