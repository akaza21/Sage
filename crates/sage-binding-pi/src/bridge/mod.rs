mod extension;
pub(crate) mod files;
pub mod install;
pub(crate) mod path;
mod refusal;
pub(crate) mod write;
pub use refusal::Refusal;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_workspace::Workspace;
use std::collections::BTreeSet;

const ASKED_PER_TURN: u8 = 32;
const STANDING_APPROVALS: usize = 128;

pub(crate) struct Bridge {
    pub ready: bool,
    pub workspace: Workspace,
    pub mode: SessionAccessMode,
    pub pending: Option<Pending>,
    pub asked: u8,
    pub standing: BTreeSet<[u8; 32]>,
    pub used: BTreeSet<String>,
    pub approved_tool: Option<String>,
    pub started_tool: Option<String>,
    pub declined: BTreeSet<String>,
}
pub(crate) struct Pending {
    pub request_id: String,
    pub prepared: files::Prepared,
    pub approved: bool,
    pub written: bool,
    pub same_request: Option<[u8; 32]>,
}
impl Bridge {
    pub(crate) fn new(workspace: Workspace) -> Self {
        Self {
            ready: false,
            workspace,
            mode: SessionAccessMode::ReadOnly,
            pending: None,
            asked: 0,
            standing: BTreeSet::new(),
            used: BTreeSet::new(),
            approved_tool: None,
            started_tool: None,
            declined: BTreeSet::new(),
        }
    }
    pub(crate) fn runs_unasked(&self, request: &files::Request) -> bool {
        match self.mode {
            SessionAccessMode::ReadOnly => false,
            SessionAccessMode::FullAccess => true,
            SessionAccessMode::AcceptEdits if request.is_edit() => true,
            SessionAccessMode::WorkspaceWrite if request.is_read_only_command() => true,
            _ => request
                .digest()
                .is_some_and(|digest| self.standing.contains(&digest)),
        }
    }
    pub(crate) fn can_ask(&mut self) -> bool {
        let allowed = self.asked < ASKED_PER_TURN;
        self.asked += u8::from(allowed);
        allowed
    }
    pub(crate) fn standing_offer(&self, request: &files::Request) -> Option<[u8; 32]> {
        request
            .digest()
            .filter(|_| self.mode != SessionAccessMode::ReadOnly)
            .filter(|_| self.standing.len() < STANDING_APPROVALS)
    }
    pub(crate) fn start_tool(&mut self, tool_id: String) {
        self.pending = None;
        self.approved_tool = Some(tool_id.clone());
        self.started_tool = Some(tool_id);
    }
    pub(crate) fn begin_turn(&mut self, mode: SessionAccessMode) {
        self.mode = mode;
        self.pending = None;
        self.asked = 0;
        self.used.clear();
        self.approved_tool = None;
        self.started_tool = None;
        self.declined.clear();
    }
}

#[cfg(test)]
mod tests;
