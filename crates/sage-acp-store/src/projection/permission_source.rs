use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionRequestSource {
    Harness,
    Browser,
    /// A browser developer-mode permission card.
    BrowserDeveloper,
}

impl PermissionRequestSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Browser => "Browser permission",
            Self::BrowserDeveloper => "Browser developer mode",
            Self::Harness => "Permission request",
        }
    }
}
