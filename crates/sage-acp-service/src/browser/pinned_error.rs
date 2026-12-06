use super::{BrowserCommand, BrowserFailure, BrowserRequest, BrowserResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinnedAppCallError {
    Failure(BrowserFailure),
    ReadOnlyBlocked,
    OriginMismatch,
    CrossOriginNavigateBlocked,
    CdpDisallowed,
}

pub trait BrowserCapability {
    fn attached_tab_id(&self) -> Option<u64> {
        None
    }
    fn list_surfaces(&self, _tabs: bool, _apps: bool) -> Result<serde_json::Value, BrowserFailure> {
        Ok(serde_json::json!({ "surfaces": [] }))
    }
    fn perform_pinned_app(
        &mut self,
        _id: &str,
        _cmd: &BrowserCommand,
    ) -> Result<BrowserResult, PinnedAppCallError> {
        Err(PinnedAppCallError::Failure(BrowserFailure::Denied))
    }
    fn perform(&mut self, request: &BrowserRequest) -> Result<BrowserResult, BrowserFailure>;
    fn refused(&mut self, _request: &BrowserRequest, _failure: BrowserFailure) {}
}
