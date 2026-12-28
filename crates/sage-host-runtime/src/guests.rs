//! Another computer that uses an open app keeps its own project, so the app's window stays where it is.

use std::sync::Arc;

use sage_core::error::AppResult;
use sage_core::sync::lock;
use sage_db::database::Database;
use sage_domain::project::ProjectSwitchRequest;
use sage_workbench_store::{ProjectRegistryStore as _, WorkbenchStore as _};

use crate::engine_state_types::HostRunMode;
use crate::local_engine::LocalHostEngine;

impl LocalHostEngine {
    pub(crate) fn runs_in_app(&self) -> bool {
        matches!(self.inner.mode, HostRunMode::InProcess)
    }

    pub(crate) fn acting_for(&self, client_id: &str) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
            guest: Some(client_id.into()),
        }
    }

    pub(crate) fn guest_project(&self) -> Option<String> {
        let guest = self.guest.as_deref()?;
        let project = lock(&self.inner.guest_projects).get(guest).cloned()?;
        let still_exists = self.database().project_summary(&project).is_ok();
        still_exists.then_some(project)
    }

    pub(crate) fn remember_guest_project(&self, project_id: &str) {
        if let Some(guest) = &self.guest {
            lock(&self.inner.guest_projects).insert(guest.to_string(), project_id.to_owned());
        }
    }

    pub(crate) fn forget_guest(&self, client_id: &str) {
        lock(&self.inner.guest_projects).remove(client_id);
    }

    /// Runs `change`. A project that it opens becomes the guest's when a guest asked for it.
    pub(crate) fn change_projects<T>(
        &self,
        change: impl FnOnce(&Database) -> AppResult<T>,
    ) -> AppResult<T> {
        let saving = self.lock_layout();
        let database = self.database();
        let before = database.active_project_id()?;
        let changed = change(database)?;
        if self.guest.is_some()
            && let Some(opened) = database.active_project_id()?
            && let Some(before) = before
            && opened != before
        {
            self.remember_guest_project(&opened);
            let _ = database.switch_project(&ProjectSwitchRequest {
                target_project_id: before,
                current_layout: None,
            });
        }
        drop(saving);
        self.sync_active_project_to_acp();
        Ok(changed)
    }
}
