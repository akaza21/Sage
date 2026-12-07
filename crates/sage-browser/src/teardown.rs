use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

pub(crate) use crate::error::TeardownError;

pub const MAX_BROWSER_TABS: usize = 64;

pub const UNCERTAIN_CLOSE_PREFIX: &str =
    "Browser is still closing; restart Sage before browsing again";

#[derive(Clone, Default)]
pub struct TeardownQuarantine {
    pending: Arc<Mutex<BTreeMap<String, bool>>>,
}

impl TeardownQuarantine {
    pub fn begin(&self, label: &str) -> Result<(), TeardownError> {
        let mut pending = self
            .pending
            .lock()
            .map_err(|error| TeardownError::LockPoisoned(error.to_string()))?;
        if pending.len() > MAX_BROWSER_TABS && !pending.contains_key(label) {
            return Err(TeardownError::CapacityExceeded);
        }
        pending.entry(label.to_owned()).or_insert(false);
        Ok(())
    }

    pub fn acknowledge<E>(&self, label: &str, result: &Result<(), E>) {
        if let Ok(mut pending) = self.pending.lock() {
            if result.is_ok() {
                pending.remove(label);
            } else if let Some(failed) = pending.get_mut(label) {
                *failed = true;
            }
        }
    }

    pub fn mark_failed(&self, label: &str) {
        if let Ok(mut pending) = self.pending.lock()
            && let Some(failed) = pending.get_mut(label)
        {
            *failed = true;
        }
    }

    pub fn blocked_message(&self) -> Option<&'static str> {
        let Ok(pending) = self.pending.lock() else {
            return Some(UNCERTAIN_CLOSE_PREFIX);
        };
        if pending.values().any(|failed| *failed) {
            Some(UNCERTAIN_CLOSE_PREFIX)
        } else if pending.is_empty() {
            None
        } else {
            Some("Browser is still closing, try again")
        }
    }

    pub fn clear_after_window_destroy(&self) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.clear();
        }
    }
}
