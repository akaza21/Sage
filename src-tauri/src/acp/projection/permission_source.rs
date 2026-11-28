use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionRequestSource {
    Harness,
    Browser,
    /// A developer-mode card (ADR-0009b).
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
