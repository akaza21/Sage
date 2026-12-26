use sage_core::sync::lock;
use std::sync::Arc;

use sage_acp_protocol::{access_mode::SessionAccessMode, scheduler::RuntimeOwner};

use super::AcpService;

pub(crate) type HarnessTurnAccess = Arc<
    dyn Fn(&RuntimeOwner) -> Option<(SessionAccessMode, Option<&'static str>, bool)> + Send + Sync,
>;

impl AcpService {
    pub fn set_harness_turn_access(&self, access: HarnessTurnAccess) {
        *lock(&self.harness_access) = Some(access);
    }
}
