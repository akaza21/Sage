use std::collections::VecDeque;

use super::QueueError;

/// FIFO entries with an optional reserve: one large item (a prompt frame)
/// that has its own byte allowance beside `byte_limit`, so ordinary items can
/// never crowd it out and it never crowds them out.
pub(crate) struct BoundedQueue<T> {
    pub(super) entries: VecDeque<(T, usize, bool)>,
    count_limit: usize,
    byte_limit: usize,
    retained_bytes: usize,
    pub(super) reserve_limit: usize,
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

    pub(super) fn front(&self) -> Option<&T> {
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
