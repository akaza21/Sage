use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

use sage_core::error::AppResult;
use sage_core::sync::lock;
use sage_domain::project::{BootstrapSnapshot, ProjectSwitchRequest};
use sage_workbench_store::WorkbenchStore as _;

use super::{BackendRuntime, RuntimeInner};

struct SwitchCoordinator {
    latest_gen: AtomicU64,
    in_flight: AtomicUsize,
    mutex: Mutex<()>,
}

pub(crate) struct ProjectSwitchTicket {
    coord: Arc<SwitchCoordinator>,
    generation: u64,
}

impl Drop for ProjectSwitchTicket {
    fn drop(&mut self) {
        self.coord.in_flight.fetch_sub(1, Ordering::AcqRel);
    }
}

static SWITCH_COORDINATORS: Mutex<Vec<(Weak<RuntimeInner>, Arc<SwitchCoordinator>)>> =
    Mutex::new(Vec::new());

impl BackendRuntime {
    fn switch_coordinator(&self) -> Arc<SwitchCoordinator> {
        let ptr = Arc::as_ptr(&self.inner);
        let mut list = lock(&SWITCH_COORDINATORS);
        list.retain(|(weak, _)| weak.strong_count() > 0);
        if let Some((_, existing)) = list.iter().find(|(weak, _)| Weak::as_ptr(weak) == ptr) {
            return Arc::clone(existing);
        }
        let coord = Arc::new(SwitchCoordinator {
            latest_gen: AtomicU64::new(0),
            in_flight: AtomicUsize::new(0),
            mutex: Mutex::new(()),
        });
        list.push((Arc::downgrade(&self.inner), Arc::clone(&coord)));
        coord
    }

    pub(crate) fn begin_project_switch(&self) -> ProjectSwitchTicket {
        let coord = self.switch_coordinator();
        coord.in_flight.fetch_add(1, Ordering::AcqRel);
        let generation = coord.latest_gen.fetch_add(1, Ordering::AcqRel) + 1;
        ProjectSwitchTicket { coord, generation }
    }

    pub(crate) fn has_project_switch_in_flight(&self) -> bool {
        self.switch_coordinator().in_flight.load(Ordering::Acquire) > 0
    }

    pub(crate) fn switch_project_if_current(
        &self,
        target_project_id: &str,
        ticket: &ProjectSwitchTicket,
    ) -> AppResult<Option<BootstrapSnapshot>> {
        let _switch = lock(&ticket.coord.mutex);
        if ticket.coord.latest_gen.load(Ordering::Acquire) != ticket.generation {
            return Ok(None);
        }
        let saving = self.lock_layout();
        self.inner.database.switch_project(&ProjectSwitchRequest {
            target_project_id: target_project_id.to_owned(),
            current_layout: None,
        })?;
        self.sync_active_project_to_acp();
        drop(saving);
        if ticket.coord.latest_gen.load(Ordering::Acquire) != ticket.generation {
            return Ok(None);
        }
        self.bootstrap().map(Some)
    }

    pub fn switch_project(&self, target_project_id: &str) -> AppResult<BootstrapSnapshot> {
        let ticket = self.begin_project_switch();
        Ok(self
            .switch_project_if_current(target_project_id, &ticket)?
            .expect("fresh switch ticket cannot be superseded under switch lock"))
    }
}
