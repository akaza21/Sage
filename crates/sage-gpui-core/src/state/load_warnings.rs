//! Tells the person when another computer runs out of memory or is overloaded.

use std::time::{Duration, Instant};

use sage_host_protocol::id::HostId;

use crate::state::WorkbenchState;

/// A computer near its limit crosses it again and again. Its mark follows, the message waits.
const SAY_AGAIN_AFTER: Duration = Duration::from_secs(30 * 60);

impl WorkbenchState {
    pub(super) fn warn_of_load(
        &mut self,
        host_id: HostId,
        is_low_on_memory: bool,
        is_overloaded: bool,
    ) {
        let HostId::Remote(iid) = host_id else {
            return;
        };
        let warning = match (is_low_on_memory, is_overloaded) {
            (true, _) => Some("Low on memory"),
            (false, true) => Some("Overloaded"),
            (false, false) => None,
        };
        let before = match warning {
            Some(warning) => self.hosts.load_warnings.insert(iid, warning),
            None => self.hosts.load_warnings.remove(&iid),
        };
        if before == warning {
            return;
        }
        self.hosts.hosts_revision = self.hosts.hosts_revision.wrapping_add(1);
        let said_at = self.hosts.load_warning_said_at.get(&iid);
        if let Some(warning) = warning
            && said_at.is_none_or(|at| at.elapsed() >= SAY_AGAIN_AFTER)
        {
            self.hosts.load_warning_said_at.insert(iid, Instant::now());
            let name = self.host_display_name(&host_id);
            let line = format!("{name}: {warning}. Agents there may be slow or stop.");
            self.push_toast(line, true);
        }
    }
}
