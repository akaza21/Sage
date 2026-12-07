use super::NativeAuthUrl;
use crate::{AuthBrowser, CodexDiscoveryRunError};

pub struct NativeBrowser;

impl AuthBrowser for NativeBrowser {
    fn open(&self, url: &NativeAuthUrl) -> Result<(), CodexDiscoveryRunError> {
        sage_acp_core::open_https(url.as_str()).map_err(|error| match error {
            sage_acp_core::BrowserError::Unavailable => CodexDiscoveryRunError::Unavailable,
            sage_acp_core::BrowserError::Failed => CodexDiscoveryRunError::Transport,
        })
    }
}
