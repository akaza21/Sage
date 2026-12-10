use std::collections::VecDeque;

use super::QueueError;

struct ReplyEntry<T> {
    item: T,
    bytes: usize,
    error_slot: bool,
}

/// Dedicated FIFO lane for replies to harness server requests (e.g. `fs/read_text_file`,
/// `fs/write_text_file`, elicitation responses, and safe RPC error replies).
///
/// Reserved error slots have independent count and per-item bounds so a full normal
/// reply lane can never block a downgraded `<= 1 KiB` JSON-RPC error reply.
pub(super) struct ReplyLane<T> {
    entries: VecDeque<ReplyEntry<T>>,
    normal_count_limit: usize,
    normal_count: usize,
    normal_byte_limit: usize,
    normal_bytes: usize,
    normal_item_limit: usize,
    error_slot_limit: usize,
    error_slots_in_use: usize,
    error_item_limit: usize,
    error_bytes: usize,
}

impl<T> ReplyLane<T> {
    pub(super) fn disabled() -> Self {
        Self {
            entries: VecDeque::new(),
            normal_count_limit: 0,
            normal_count: 0,
            normal_byte_limit: 0,
            normal_bytes: 0,
            normal_item_limit: 0,
            error_slot_limit: 0,
            error_slots_in_use: 0,
            error_item_limit: 0,
            error_bytes: 0,
        }
    }

    pub(super) fn configured(
        normal_count_limit: usize,
        normal_byte_limit: usize,
        normal_item_limit: usize,
        error_slot_limit: usize,
        error_item_limit: usize,
    ) -> Self {
        Self {
            entries: VecDeque::new(),
            normal_count_limit,
            normal_count: 0,
            normal_byte_limit,
            normal_bytes: 0,
            normal_item_limit,
            error_slot_limit,
            error_slots_in_use: 0,
            error_item_limit,
            error_bytes: 0,
        }
    }

    pub(super) fn try_push_normal_with(
        &mut self,
        bytes: usize,
        build: impl FnOnce() -> T,
    ) -> Result<(), QueueError> {
        if bytes > self.normal_item_limit {
            return Err(QueueError::ReplyItemTooLarge);
        }
        if self.normal_count >= self.normal_count_limit {
            return Err(QueueError::CountCapacity);
        }
        let next_bytes = self
            .normal_bytes
            .checked_add(bytes)
            .ok_or(QueueError::ByteCapacity)?;
        if next_bytes > self.normal_byte_limit {
            return Err(QueueError::ByteCapacity);
        }
        self.entries
            .try_reserve_exact(1)
            .map_err(|_| QueueError::ByteCapacity)?;
        let item = build();
        self.entries.push_back(ReplyEntry {
            item,
            bytes,
            error_slot: false,
        });
        self.normal_count += 1;
        self.normal_bytes = next_bytes;
        Ok(())
    }

    pub(super) fn try_push_error_with(
        &mut self,
        bytes: usize,
        build: impl FnOnce() -> T,
    ) -> Result<(), QueueError> {
        if bytes > self.error_item_limit {
            return Err(QueueError::ReplyItemTooLarge);
        }
        if self.error_slots_in_use >= self.error_slot_limit {
            return Err(QueueError::CountCapacity);
        }
        let next_bytes = self
            .error_bytes
            .checked_add(bytes)
            .ok_or(QueueError::ByteCapacity)?;
        self.entries
            .try_reserve_exact(1)
            .map_err(|_| QueueError::ByteCapacity)?;
        let item = build();
        self.entries.push_back(ReplyEntry {
            item,
            bytes,
            error_slot: true,
        });
        self.error_slots_in_use += 1;
        self.error_bytes = next_bytes;
        Ok(())
    }

    pub(super) fn pop(&mut self) -> Option<T> {
        let entry = self.entries.pop_front()?;
        if entry.error_slot {
            self.error_slots_in_use -= 1;
            self.error_bytes -= entry.bytes;
        } else {
            self.normal_count -= 1;
            self.normal_bytes -= entry.bytes;
        }
        Some(entry.item)
    }

    pub(super) fn usage(&self) -> (usize, usize) {
        (self.entries.len(), self.normal_bytes + self.error_bytes)
    }

    pub(super) fn all_items_match(&self, mut predicate: impl FnMut(&T) -> bool) -> bool {
        self.entries.iter().all(|entry| predicate(&entry.item))
    }
}
