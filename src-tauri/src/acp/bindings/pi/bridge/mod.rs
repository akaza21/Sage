mod extension;
pub(crate) mod files;
pub(crate) mod install;
pub(crate) mod path;
mod refusal;
pub(crate) mod write;
pub(crate) use refusal::Refusal;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_workspace::Workspace;

pub(crate) struct Bridge {
    pub ready: bool,
    pub workspace: Workspace,
    pub mode: SessionAccessMode,
    pub pending: Option<Pending>,
    pub writes: u8,
    pub used: std::collections::BTreeSet<String>,
    pub approved_tool: Option<String>,
    pub declined: std::collections::BTreeSet<String>,
}
pub(crate) struct Pending {
    pub request_id: String,
    pub prepared: files::Prepared,
    pub approved: bool,
    pub written: bool,
}
impl Bridge {
    pub(crate) fn new(workspace: Workspace) -> Self {
        Self {
            ready: false,
            workspace,
            mode: SessionAccessMode::ReadOnly,
            pending: None,
            writes: 0,
            used: std::collections::BTreeSet::new(),
            approved_tool: None,
            declined: std::collections::BTreeSet::new(),
        }
    }
    pub(crate) fn begin_turn(&mut self, mode: SessionAccessMode) {
        self.mode = mode;
        self.pending = None;
        self.writes = 0;
        self.used.clear();
        self.approved_tool = None;
        self.declined.clear();
    }
}

#[cfg(test)]
mod tests;
