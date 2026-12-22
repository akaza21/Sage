//! HTML artifact preview sandbox isolation config and CDP fetch/init guards.

use serde_json::{Value, json};

/// One persisted open annotation mark synced into a sandboxed HTML artifact DOM.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SandboxAnnotationMark {
    pub id: String,
    pub quote: String,
    pub comment: String,
    pub meta: String,
    pub occurrence: usize,
}

/// Isolation config for a locked-down HTML artifact preview browser context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactSandboxConfig {
    pub allowed_url: String,
    pub auth_token: String,
}

/// Operating mode of a `BrowserPane`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum BrowserPaneMode {
    #[default]
    Standard,
    ArtifactSandbox(ArtifactSandboxConfig),
}

impl BrowserPaneMode {
    pub fn sandbox_config(&self) -> Option<&ArtifactSandboxConfig> {
        match self {
            Self::Standard => None,
            Self::ArtifactSandbox(cfg) => Some(cfg),
        }
    }

    pub fn is_artifact_sandbox(&self) -> bool {
        matches!(self, Self::ArtifactSandbox(_))
    }

    pub fn allows_navigation_to(&self, normalized_url: &str) -> bool {
        match self {
            Self::Standard => true,
            Self::ArtifactSandbox(cfg) => cfg.allowed_url == normalized_url,
        }
    }
}

/// Pre-document JS guard injected into sandboxed HTML artifact previews via CDP
/// `Page.addScriptToEvaluateOnNewDocument` as defense-in-depth alongside CSP `sandbox`,
/// `form-action 'none'`, `Fetch.enable` interception, and `--host-resolver-rules`.
pub const ARTIFACT_SANDBOX_GUARD_JS: &str = include_str!("../sandbox_guard.js");

/// Returns `true` only when a CDP-intercepted request in artifact sandbox mode is a `GET`
/// for the exact pre-authorized ephemeral preview URL.
pub fn is_sandbox_request_allowed(
    config: &ArtifactSandboxConfig,
    request_url: &str,
    method: &str,
) -> bool {
    method.eq_ignore_ascii_case("GET") && request_url == config.allowed_url
}

/// Returns the ordered CDP setup commands that lock down a Chromium page target for
/// sandboxed HTML artifact preview (JS guard, per-session token header, `Fetch.enable`,
/// and file-chooser interception).
pub fn sandbox_init_commands(
    config: &ArtifactSandboxConfig,
    token_header: &str,
) -> [(&'static str, Value); 5] {
    [
        (
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": ARTIFACT_SANDBOX_GUARD_JS, "runImmediately": true }),
        ),
        ("Network.enable", json!({})),
        (
            "Network.setExtraHTTPHeaders",
            json!({ "headers": { token_header: config.auth_token } }),
        ),
        (
            "Fetch.enable",
            json!({ "patterns": [{ "urlPattern": "*" }] }),
        ),
        (
            "Page.setInterceptFileChooserDialog",
            json!({ "enabled": true }),
        ),
    ]
}

/// Evaluates a CDP `Fetch.requestPaused` event under `ArtifactSandboxConfig`, returning the
/// exact `(cdp_method, params)` command to continue the authorized document load or fail any
/// outbound request, form submission, redirect, or subresource fetch.
pub fn sandbox_fetch_command(
    config: &ArtifactSandboxConfig,
    cdp_msg: &Value,
) -> Option<(&'static str, Value)> {
    if cdp_msg["method"].as_str() != Some("Fetch.requestPaused") {
        return None;
    }
    let ptr = |p| cdp_msg.pointer(p).and_then(Value::as_str);
    let request_id = ptr("/params/requestId")?;
    if is_sandbox_request_allowed(
        config,
        ptr("/params/request/url").unwrap_or(""),
        ptr("/params/request/method").unwrap_or(""),
    ) {
        return Some(("Fetch.continueRequest", json!({ "requestId": request_id })));
    }
    // W56: reply 204 No Content to blocked top-level Document navigations so Chromium cancels
    // the navigation without replacing the active sandboxed artifact with an error page.
    if ptr("/params/resourceType") == Some("Document") {
        return Some((
            "Fetch.fulfillRequest",
            json!({ "requestId": request_id, "responseCode": 204, "responseHeaders": [] }),
        ));
    }
    Some((
        "Fetch.failRequest",
        json!({ "requestId": request_id, "errorReason": "BlockedByClient" }),
    ))
}
