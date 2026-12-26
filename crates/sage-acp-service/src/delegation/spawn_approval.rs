//! Locked owner default F1: first-spawn approval ("Allow for this chat") and
//! unconditional approval for write-capable children in a shared workspace.

use std::collections::VecDeque;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::sync::lock;
use sage_workbench_store::WorkspaceMode;

const MAX_APPROVED_PARENTS: usize = 512;

#[derive(Default)]
pub(super) struct SpawnApprovalPolicy {
    waived: AtomicBool,
    approved_parents: Mutex<VecDeque<(String, String)>>,
}

impl SpawnApprovalPolicy {
    pub(super) fn set_required(&self, required: bool) {
        self.waived.store(!required, Ordering::Release);
    }

    pub(super) fn requires_approval(
        &self,
        project: &str,
        parent: &str,
        workspace: WorkspaceMode,
        access: SessionAccessMode,
    ) -> bool {
        let writes_shared = workspace == WorkspaceMode::Shared
            && !matches!(
                access,
                SessionAccessMode::ReadOnly | SessionAccessMode::Plan
            );
        !self.waived.load(Ordering::Acquire) && (writes_shared || !self.allows(project, parent))
    }

    fn allows(&self, project: &str, parent: &str) -> bool {
        let approved = lock(&self.approved_parents);
        approved.iter().any(|(p, c)| p == project && c == parent)
    }

    pub(super) fn allow_for_chat(&self, project: &str, parent: &str) {
        let mut approved = lock(&self.approved_parents);
        approved.retain(|(p, c)| p != project || c != parent);
        approved.push_back((project.to_owned(), parent.to_owned()));
        if approved.len() > MAX_APPROVED_PARENTS {
            approved.pop_front();
        }
    }
}
