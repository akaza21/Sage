use std::sync::{Arc, Mutex};

use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_core::sync::lock;

pub type OwnerNoticeSink = Arc<dyn Fn(&RuntimeOwner) + Send + Sync>;

/// What the runtime of one owner last reported. The sink hears of a change outside the lock.
pub struct OwnerChannel<T> {
    entry: Mutex<Option<(RuntimeOwner, T)>>,
    sink: Mutex<Option<OwnerNoticeSink>>,
}

impl<T> Default for OwnerChannel<T> {
    fn default() -> Self {
        Self {
            entry: Mutex::new(None),
            sink: Mutex::new(None),
        }
    }
}

impl<T: Default> OwnerChannel<T> {
    pub fn set_sink(&self, sink: OwnerNoticeSink) {
        *lock(&self.sink) = Some(sink);
    }

    pub fn reserve(&self, owner: RuntimeOwner) {
        *lock(&self.entry) = Some((owner, T::default()));
    }

    pub(crate) fn read<R>(
        &self,
        owner: &RuntimeOwner,
        read: impl FnOnce(&mut T) -> R,
    ) -> Option<R> {
        let mut entry = lock(&self.entry);
        let (reserved, value) = entry.as_mut()?;
        (reserved == owner).then(|| read(value))
    }

    pub(crate) fn change(&self, owner: &RuntimeOwner, change: impl FnOnce(&mut T) -> bool) {
        if self.read(owner, change) != Some(true) {
            return;
        }
        let sink = lock(&self.sink).clone();
        if let Some(sink) = sink {
            sink(owner);
        }
    }

    pub fn clear(&self, owner: &RuntimeOwner) {
        lock(&self.entry).take_if(|(reserved, _)| reserved == owner);
    }

    pub fn clear_all(&self) {
        *lock(&self.entry) = None;
    }
}
