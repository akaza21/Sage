use super::NativeAuthUrl;
use crate::acp::bindings::codex::{AuthBrowser, CodexDiscoveryRunError};

pub(crate) struct NativeBrowser;

impl AuthBrowser for NativeBrowser {
    fn open(&self, url: &NativeAuthUrl) -> Result<(), CodexDiscoveryRunError> {
        sage_acp_core::system_browser::open_https(url.as_str()).map_err(|error| match error {
            sage_acp_core::system_browser::BrowserError::Unavailable => {
                CodexDiscoveryRunError::Unavailable
            }
            sage_acp_core::system_browser::BrowserError::Failed => {
                CodexDiscoveryRunError::Transport
            }
        })
    }
}
