use sage_core::sync::lock;
use std::sync::{Arc, Mutex};

use sage_acp_protocol::{access_mode::SessionAccessMode, scheduler::RuntimeOwner};

use super::AcpService;

pub(crate) type HarnessTurnAccess = Arc<
    dyn Fn(&RuntimeOwner) -> Option<(SessionAccessMode, Option<&'static str>, bool)> + Send + Sync,
>;

#[derive(Default)]
pub(super) struct HarnessAccessSlot(Mutex<Option<HarnessTurnAccess>>);

impl HarnessAccessSlot {
    pub(super) fn get(&self) -> Option<HarnessTurnAccess> {
        lock(&self.0).clone()
    }

    fn set(&self, access: HarnessTurnAccess) {
        *lock(&self.0) = Some(access);
    }
}

impl AcpService {
    pub fn set_harness_turn_access(&self, access: HarnessTurnAccess) {
        for lane in self.lanes() {
            lane.runtime.harness_access.set(Arc::clone(&access));
        }
    }
}
