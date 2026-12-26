use std::collections::VecDeque;

use super::QueueError;

/// How many entries and bytes one kind of item may hold in a queue.
#[derive(Default)]
pub(super) struct Budget {
    count_limit: usize,
    byte_limit: usize,
    count: usize,
    bytes: usize,
}

impl Budget {
    pub(super) fn new(count_limit: usize, byte_limit: usize) -> Self {
        Self {
            count_limit,
            byte_limit,
            count: 0,
            bytes: 0,
        }
    }

    pub(super) fn admit(&self, bytes: usize) -> Result<(), QueueError> {
        if self.count >= self.count_limit {
            return Err(QueueError::CountCapacity);
        }
        if bytes > self.byte_limit - self.bytes {
            return Err(QueueError::ByteCapacity);
        }
        Ok(())
    }

    pub(super) fn take(&mut self, bytes: usize) {
        self.count += 1;
        self.bytes += bytes;
    }

    pub(super) fn release(&mut self, bytes: usize) {
        self.count -= 1;
        self.bytes -= bytes;
    }

    pub(super) fn usage(&self) -> (usize, usize) {
        (self.count, self.bytes)
    }
}

/// A first-in, first-out queue with two separate budgets, so that ordinary items never crowd out
/// reserved ones (a prompt among data, an error among replies), nor the other way round.
pub(super) struct Lane<T> {
    entries: VecDeque<(T, usize, bool)>,
    ordinary: Budget,
    pub(super) reserved: Budget,
}

impl<T> Lane<T> {
    pub(super) fn new(ordinary: Budget, reserved: Budget) -> Self {
        Self {
            entries: VecDeque::new(),
            ordinary,
            reserved,
        }
    }

    pub(super) fn push(
        &mut self,
        bytes: usize,
        reserved: bool,
        build: impl FnOnce() -> T,
    ) -> Result<(), QueueError> {
        let budget = if reserved {
            &mut self.reserved
        } else {
            &mut self.ordinary
        };
        budget.admit(bytes)?;
        make_room(&mut self.entries)?;
        self.entries.push_back((build(), bytes, reserved));
        budget.take(bytes);
        Ok(())
    }

    pub(super) fn pop(&mut self) -> Option<T> {
        let (item, bytes, reserved) = self.entries.pop_front()?;
        if reserved {
            self.reserved.release(bytes);
        } else {
            self.ordinary.release(bytes);
        }
        Some(item)
    }

    pub(super) fn items(&self) -> impl Iterator<Item = &T> {
        self.entries.iter().map(|(item, _, _)| item)
    }

    pub(super) fn usage(&self) -> (usize, usize) {
        let bytes = self.ordinary.bytes + self.reserved.bytes;
        (self.entries.len(), bytes)
    }
}

pub(super) fn make_room<T>(entries: &mut VecDeque<T>) -> Result<(), QueueError> {
    entries.try_reserve(1).map_err(|_| QueueError::ByteCapacity)
}
