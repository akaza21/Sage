use crate::{BrowserCapability, BrowserFailure, BrowserRequest, BrowserResult, BrowserScope};

#[derive(Default)]
pub struct FakeBrowserCapability {}

impl FakeBrowserCapability {
    pub fn open_tab(&mut self, _: BrowserScope) {}
}

impl BrowserCapability for FakeBrowserCapability {
    fn perform(&mut self, _: &BrowserRequest) -> Result<BrowserResult, BrowserFailure> {
        Err(BrowserFailure::Unavailable)
    }
}
