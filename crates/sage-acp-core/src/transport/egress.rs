use std::collections::VecDeque;

use sage_core::limits::CONTROL_ITEM_BYTES;

mod lane;

use lane::{Budget, Lane, make_room};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueError {
    CountCapacity,
    ByteCapacity,
    ControlItemTooLarge,
    ReplyItemTooLarge,
}

struct ControlEntry<T> {
    item: T,
    reserved: bool,
    bytes: usize,
    deadline_ms: u64,
}

/// A non-borrowing data/control queue. Control capacity is reserved *inside*
/// total capacity and is always selected before the next data item.
pub struct ReservedQueue<T> {
    data: Lane<T>,
    reply: Lane<T>,
    reply_item_max: usize,
    reply_error_max: usize,
    control: VecDeque<ControlEntry<T>>,
    control_budget: Budget,
    ordinary_control_limit: usize,
    reserved_in_use: usize,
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
            data: Lane::new(Budget::new(data_count, data_bytes), Budget::new(1, 0)),
            reply: Lane::new(Budget::default(), Budget::default()),
            reply_item_max: 0,
            reply_error_max: 0,
            control: VecDeque::new(),
            control_budget: Budget::new(control_count, control_bytes),
            ordinary_control_limit: control_count,
            reserved_in_use: 0,
        })
    }

    pub fn with_reply_lane(
        mut self,
        normal_count: usize,
        normal_bytes: usize,
        normal_item_max: usize,
        error_slots: usize,
        error_item_max: usize,
    ) -> Self {
        self.reply = Lane::new(
            Budget::new(normal_count, normal_bytes),
            Budget::new(error_slots, usize::MAX),
        );
        self.reply_item_max = normal_item_max;
        self.reply_error_max = error_item_max;
        self
    }

    pub fn try_push_reply_with(
        &mut self,
        bytes: usize,
        build: impl FnOnce() -> T,
    ) -> Result<(), QueueError> {
        if bytes > self.reply_item_max {
            return Err(QueueError::ReplyItemTooLarge);
        }
        self.reply.push(bytes, false, build)
    }

    pub fn try_push_reply_error_with(
        &mut self,
        bytes: usize,
        build: impl FnOnce() -> T,
    ) -> Result<(), QueueError> {
        if bytes > self.reply_error_max {
            return Err(QueueError::ReplyItemTooLarge);
        }
        self.reply.push(bytes, true, build)
    }

    pub fn try_push_data_with(
        &mut self,
        bytes: usize,
        build: impl FnOnce() -> T,
    ) -> Result<(), QueueError> {
        self.data.push(bytes, false, build)
    }

    pub fn with_prompt_reserve(mut self, bytes: usize) -> Self {
        self.data.reserved = Budget::new(1, bytes);
        self
    }

    pub fn try_push_prompt_with(
        &mut self,
        bytes: usize,
        build: impl FnOnce() -> T,
    ) -> Result<(), QueueError> {
        self.data.push(bytes, true, build)
    }

    pub fn with_control_reserve(mut self, count: usize) -> Self {
        self.ordinary_control_limit = self.ordinary_control_limit.saturating_sub(count);
        self
    }

    pub fn try_push_control_with(
        &mut self,
        bytes: usize,
        deadline_ms: u64,
        build: impl FnOnce() -> T,
    ) -> Result<(), QueueError> {
        if self.control.len() - self.reserved_in_use >= self.ordinary_control_limit {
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
        if bytes > CONTROL_ITEM_BYTES {
            return Err(QueueError::ControlItemTooLarge);
        }
        self.control_budget.admit(bytes)?;
        make_room(&mut self.control)?;
        self.control.push_back(ControlEntry {
            item: build(),
            reserved,
            bytes,
            deadline_ms,
        });
        self.control_budget.take(bytes);
        self.reserved_in_use += usize::from(reserved);
        Ok(())
    }

    pub fn pop(&mut self) -> Option<T> {
        self.pop_control()
            .or_else(|| self.reply.pop())
            .or_else(|| self.data.pop())
    }

    /// Selects only the highest-priority control item, leaving queued data in
    /// place. Process drivers use this between decoded frames so cancellation
    /// cannot be delayed by the remainder of an already-read data chunk.
    pub(crate) fn pop_control(&mut self) -> Option<T> {
        self.pop_control_if(|_| true)
    }

    pub fn pop_control_if(&mut self, mut pred: impl FnMut(&T) -> bool) -> Option<T> {
        let (index, _) = self
            .control
            .iter()
            .enumerate()
            .filter(|(_, entry)| pred(&entry.item))
            .min_by_key(|(_, entry)| entry.deadline_ms)?;
        let entry = self.control.remove(index)?;
        self.control_budget.release(entry.bytes);
        self.reserved_in_use -= usize::from(entry.reserved);
        Some(entry.item)
    }

    pub fn pop_data_if(&mut self, pred: impl FnOnce(&T) -> bool) -> Option<T> {
        self.data_front()
            .is_some_and(pred)
            .then(|| self.data.pop())?
    }

    pub fn data_front(&self) -> Option<&T> {
        self.data.items().next()
    }

    pub fn data_usage(&self) -> (usize, usize) {
        self.data.usage()
    }

    pub fn control_usage(&self) -> (usize, usize) {
        self.control_budget.usage()
    }

    pub fn reply_usage(&self) -> (usize, usize) {
        self.reply.usage()
    }

    pub fn all_items_match(&self, predicate: impl FnMut(&T) -> bool) -> bool {
        let control = self.control.iter().map(|entry| &entry.item);
        let lanes = self.data.items().chain(self.reply.items());
        lanes.chain(control).all(predicate)
    }
}
