use sage_acp_protocol::intent::session_event::{
    SESSION_ACTIVITIES_MAX, SessionActivity, SessionActivityState,
};

use super::{CodexAdapter, push_bounded};

impl CodexAdapter {
    pub(crate) fn track_running_hook(&mut self, row: &SessionActivity) {
        self.forget_running_hook(row);
        push_bounded(&mut self.running_hooks, SESSION_ACTIVITIES_MAX, row.clone());
    }

    pub(crate) fn forget_running_hook(&mut self, row: &SessionActivity) {
        self.running_hooks.retain(|running| running.id != row.id);
    }

    pub(crate) fn clear_running_hooks(&mut self) {
        self.running_hooks.clear();
    }

    pub(crate) fn cancel_running_hooks(&mut self) -> Vec<SessionActivity> {
        let mut rows = std::mem::take(&mut self.running_hooks);
        for row in &mut rows {
            row.state = SessionActivityState::Cancelled;
            row.progress = None;
        }
        rows
    }
}
