use serde_json::{Value, json};

use super::super::sandbox_bridge::{SANDBOX_BRIDGE_BINDING, SANDBOX_BRIDGE_JS};

pub const SANDBOX_LIB_FILENAMES: &[&str] =
    &["preact-htm.min.js", "sage-charts.min.js", "sage-ui.css"];

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SandboxAnnotationMark {
    pub id: String,
    pub quote: String,
    pub comment: String,
    pub meta: String,
    pub occurrence: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactSandboxConfig {
    pub allowed_url: String,
    pub allowed_doc_prefix: String,
    pub allowed_lib_prefix: String,
    pub allowed_media_url: Option<String>,
    pub allow_audio: bool,
    pub auth_token: String,
}

impl ArtifactSandboxConfig {
    pub fn for_html(allowed_url: String, auth_token: String) -> Self {
        let (doc_prefix, lib_prefix) = derive_prefixes(&allowed_url);
        Self {
            allowed_url,
            allowed_doc_prefix: doc_prefix,
            allowed_lib_prefix: lib_prefix,
            allowed_media_url: None,
            allow_audio: false,
            auth_token,
        }
    }

    pub fn for_media(allowed_url: String, allowed_media_url: String, auth_token: String) -> Self {
        let (doc_prefix, lib_prefix) = derive_prefixes(&allowed_url);
        Self {
            allowed_url,
            allowed_doc_prefix: doc_prefix,
            allowed_lib_prefix: lib_prefix,
            allowed_media_url: Some(allowed_media_url),
            allow_audio: true,
            auth_token,
        }
    }

    pub fn allows_doc_url(&self, url: &str) -> bool {
        if url == self.allowed_url {
            return true;
        }
        if self.allowed_doc_prefix.is_empty() {
            return false;
        }
        let Some(rest) = url.strip_prefix(&self.allowed_doc_prefix) else {
            return false;
        };
        let Some(digits) = rest.strip_prefix('r').and_then(|s| s.strip_suffix(".html")) else {
            return false;
        };
        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
    }

    pub fn allows_lib_url(&self, url: &str) -> bool {
        if self.allowed_lib_prefix.is_empty() || url.contains(['?', '#', '\\', '%']) {
            return false;
        }
        let Some(name) = url.strip_prefix(&self.allowed_lib_prefix) else {
            return false;
        };
        SANDBOX_LIB_FILENAMES.contains(&name)
    }

    pub fn allows_media_url(&self, url: &str) -> bool {
        self.allowed_media_url
            .as_deref()
            .is_some_and(|allowed| allowed == url)
    }
}

fn derive_prefixes(allowed_url: &str) -> (String, String) {
    let Ok(parsed) = url::Url::parse(allowed_url) else {
        return (String::new(), String::new());
    };
    let origin = parsed.origin().ascii_serialization();
    let lib_prefix = format!("{origin}/_sage/lib/");
    let path = parsed.path();
    let doc_prefix = match path.rsplit_once('/') {
        Some((dir, _)) if dir.starts_with("/artifact/") => format!("{origin}{dir}/"),
        _ => String::new(),
    };
    (doc_prefix, lib_prefix)
}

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
            Self::ArtifactSandbox(cfg) => cfg.allows_doc_url(normalized_url),
        }
    }
}

pub const ARTIFACT_SANDBOX_GUARD_JS: &str = include_str!("../sandbox_guard.js");

pub fn is_sandbox_request_allowed(
    config: &ArtifactSandboxConfig,
    request_url: &str,
    method: &str,
) -> bool {
    method.eq_ignore_ascii_case("GET")
        && (config.allows_doc_url(request_url)
            || config.allows_lib_url(request_url)
            || config.allows_media_url(request_url))
}

pub fn sandbox_init_commands(
    config: &ArtifactSandboxConfig,
    token_header: &str,
) -> [(&'static str, Value); 8] {
    [
        ("Runtime.enable", json!({})),
        (
            "Runtime.addBinding",
            json!({ "name": SANDBOX_BRIDGE_BINDING }),
        ),
        (
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": ARTIFACT_SANDBOX_GUARD_JS, "runImmediately": true }),
        ),
        (
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": SANDBOX_BRIDGE_JS, "runImmediately": true }),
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
