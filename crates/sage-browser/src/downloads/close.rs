use std::{
    fmt::Display,
    sync::{Mutex, MutexGuard},
};

use crate::error::DownloadError;

use super::{DownloadRegistry, DownloadView, is_cancelable};

fn lock(d: &Mutex<DownloadRegistry>) -> Result<MutexGuard<'_, DownloadRegistry>, DownloadError> {
    d.lock()
        .map_err(|e| DownloadError::LockPoisoned(e.to_string()))
}

pub fn cancel_after_native<E: Display>(
    downloads: &Mutex<DownloadRegistry>,
    tab_id: &str,
    id: u64,
    native: impl FnOnce() -> Result<(), E>,
) -> Result<Vec<DownloadView>, DownloadError> {
    let cancelable = lock(downloads)?
        .entries
        .get(&id)
        .is_some_and(|entry| entry.tab_id == tab_id && is_cancelable(entry.state));
    if !cancelable {
        return Err(DownloadError::Rejected("browser download unavailable"));
    }
    native().map_err(|error| DownloadError::Native(error.to_string()))?;
    let mut registry = lock(downloads)?;
    if !registry.cancel(tab_id, id) {
        return Err(DownloadError::Rejected("browser download unavailable"));
    }
    Ok(registry.views(tab_id))
}

pub fn cancel_tab_after_native<E: Display>(
    downloads: &Mutex<DownloadRegistry>,
    tab_id: &str,
    native: impl FnOnce(Vec<u64>) -> Result<(), E>,
) -> Result<(), DownloadError> {
    let ids = lock(downloads)?
        .entries
        .iter()
        .filter_map(|(id, entry)| {
            (entry.tab_id == tab_id && is_cancelable(entry.state)).then_some(*id)
        })
        .collect::<Vec<_>>();
    let result = if ids.is_empty() {
        Ok(())
    } else {
        native(ids.clone()).map_err(|error| DownloadError::Native(error.to_string()))
    };
    let mut registry = lock(downloads)?;
    if result.is_ok() {
        registry.cancel_tab(tab_id);
    } else {
        for id in ids {
            if registry
                .entries
                .get(&id)
                .is_some_and(|entry| is_cancelable(entry.state))
            {
                registry.settle(id, "error");
            }
        }
        registry.forget_tab(tab_id);
    }
    result
}
