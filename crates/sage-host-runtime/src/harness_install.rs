//! Contained 1-click curated harness CLI installer driven strictly by static
//! `KNOWN_HARNESS_SPECS` lookup (never accepts arbitrary command strings).

use sage_core::error::{AppError, AppResult};
use sage_host_protocol::rpc::WireHarnessInstallStatus;

use crate::local_engine::LocalHostEngine;

#[derive(Default)]
pub struct HarnessInstallManager;

impl HarnessInstallManager {
    pub(crate) fn cancel_all(&self) {}
}

impl LocalHostEngine {
    pub fn install_harness(&self, harness_id: &str) -> AppResult<WireHarnessInstallStatus> {
        Err(AppError::InvalidRequest(format!(
            "Harness installation for '{harness_id}' is not initialized yet."
        )))
    }

    pub fn cancel_harness_install(&self, _install_id: &str) {}
}
