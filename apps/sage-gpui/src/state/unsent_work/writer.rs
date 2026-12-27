use sage_core::sync::lock;
use std::sync::{Arc, Mutex};

use sage_workbench_store::{SettingsStore, UnsentWorkRow};

use super::{Body, Key};
use crate::runtime::SaveFirst;
use crate::state::WorkbenchState;

pub(super) struct Change {
    pub(super) key: Key,
    pub(super) body: Option<Body>,
}

#[derive(Default)]
pub(super) struct NotKept {
    pub(super) too_large: Vec<Key>,
    pub(super) failed: Vec<Key>,
}

#[derive(Clone, Default)]
pub(super) struct Writer {
    pub(super) waiting: Arc<Mutex<Vec<Change>>>,
    writing: Arc<Mutex<()>>,
    pub(super) not_kept: Arc<Mutex<NotKept>>,
}

impl Writer {
    pub(super) fn write_waiting(&self, settings: &SettingsStore) {
        let _writing = lock(&self.writing);
        let changes = std::mem::take(&mut *lock(&self.waiting));
        if changes.is_empty() {
            return;
        }
        let keys: Vec<_> = changes.iter().map(|change| change.key.clone()).collect();
        let rows = changes.into_iter().map(|change| UnsentWorkRow {
            chat_id: change.key.0,
            part: change.key.1,
            body: change.body.map(|body| body()),
        });
        let rows: Vec<_> = rows.collect();
        match settings.save_unsent_work(rows) {
            Ok(too_large) => lock(&self.not_kept).too_large.extend(too_large),
            Err(error) => {
                tracing::warn!(%error, "unsent work could not be saved");
                lock(&self.not_kept).failed.extend(keys);
            }
        }
    }
}

impl WorkbenchState {
    pub fn save_unsent_work_now(&mut self) {
        self.queue_unsent_changes();
        self.write_waiting()();
        if let Some(write) = self.right_pane_tabs_to_keep() {
            write();
        }
    }

    pub(super) fn write_waiting(&self) -> SaveFirst {
        let writer = self.async_refresh.unsent.writer.clone();
        let runtime = self.runtime.clone();
        Box::new(move || writer.write_waiting(runtime.settings()))
    }
}
