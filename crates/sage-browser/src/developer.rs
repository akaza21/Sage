use serde_json::{Map, Value};

use super::BrowserFailure;
pub(crate) mod screenshot;
pub(crate) use screenshot::ScreenshotCapture;
pub(crate) mod switch;
#[cfg(any(test, feature = "test-support"))]
pub(crate) use switch::switch_generation;
pub(crate) use switch::switch_is_current;

const EVALUATE: &[&str] = &[
    "expression",
    "silent",
    "userGesture",
    "awaitPromise",
    "throwOnSideEffect",
    "timeout",
    "disableBreaks",
    "replMode",
];

pub(crate) const DEVELOPER_OBJECT_GROUP: &str = "sage-developer-mode";

pub(crate) const EVALUATE_TIMEOUT_MS: u64 = 25_000;

pub fn releases_on_completion(method: &str, params: &str) -> bool {
    matches!(method, "Runtime.evaluate" | "Runtime.callFunctionOn")
        && serde_json::from_str::<Value>(params)
            .is_ok_and(|params| params["objectGroup"] == DEVELOPER_OBJECT_GROUP)
}

pub fn release_params() -> String {
    serde_json::json!({ "objectGroup": DEVELOPER_OBJECT_GROUP }).to_string()
}

const ALLOWED: &[(&str, &[&str])] = &[
    ("Runtime.evaluate", EVALUATE),
    ("Runtime.getHeapUsage", &[]),
    (
        "Page.navigate",
        &["url", "referrer", "transitionType", "referrerPolicy"],
    ),
    ("Page.reload", &["ignoreCache"]),
    ("Page.stopLoading", &[]),
    ("Page.getFrameTree", &[]),
    ("Page.getNavigationHistory", &[]),
    ("Page.getLayoutMetrics", &[]),
    (
        "Page.captureScreenshot",
        &[
            "format",
            "quality",
            "clip",
            "fromSurface",
            "captureBeyondViewport",
            "optimizeForSpeed",
        ],
    ),
];

pub fn allowed_methods() -> Vec<&'static str> {
    ALLOWED.iter().map(|(method, _)| *method).collect()
}

pub(crate) fn admit_method_shape(method: &str) -> Result<(), BrowserFailure> {
    let valid_part =
        |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric());
    match method.split_once('.') {
        Some((domain, command))
            if method.len() <= 128 && valid_part(domain) && valid_part(command) =>
        {
            Ok(())
        }
        _ => Err(BrowserFailure::InvalidRequest),
    }
}

pub(crate) fn admit_command(
    method: &str,
    params: &Map<String, Value>,
    _origin: &str,
) -> Result<(), BrowserFailure> {
    let Some((_, keys)) = ALLOWED.iter().find(|(allowed, _)| *allowed == method) else {
        return Err(BrowserFailure::Denied);
    };
    if !params.keys().all(|key| keys.contains(&key.as_str())) {
        return Err(BrowserFailure::Denied);
    }
    if method == "Runtime.evaluate"
        && let Some(expr) = params.get("expression").and_then(Value::as_str)
        && references_cookie_api(expr)
    {
        return Err(BrowserFailure::Denied);
    }
    if method == "Page.captureScreenshot" {
        ScreenshotCapture::parse(params)?;
    }
    Ok(())
}

/// Denies direct cookie API reads via developer-mode `Runtime.evaluate` (`P3-12`, `BP-7`).
fn references_cookie_api(expr: &str) -> bool {
    let compact: String = expr
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    compact.contains(".cookie")
        || compact.contains("['cookie']")
        || compact.contains("[\"cookie\"]")
        || compact.contains("[`cookie`]")
        || compact.contains("cookiestore")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CdpAuditOutcome {
    Granted,
    Revoked,
    Sent,
    Ok,
    Denied,
    Blocked,
    Failed(BrowserFailure),
}

impl CdpAuditOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Granted => "granted",
            Self::Revoked => "revoked",
            Self::Sent => "sent",
            Self::Ok => "ok",
            Self::Denied => "denied",
            Self::Blocked => "blocked",
            Self::Failed(BrowserFailure::Capacity) => "capacity",
            Self::Failed(BrowserFailure::OutcomeUnknown) => "outcomeUnknown",
            Self::Failed(
                BrowserFailure::Denied | BrowserFailure::NoAttachment | BrowserFailure::UserControl,
            ) => "denied",
            Self::Failed(BrowserFailure::InvalidRequest) => "blocked",
            Self::Failed(_) => "unavailable",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdpAuditEntry {
    pub session_id: String,
    pub tab_id: u64,
    pub origin: String,
    pub method: String,
    pub params: String,
    pub result_bytes: Option<usize>,
    pub outcome: CdpAuditOutcome,
}

pub trait DeveloperModePolicy: Send + Sync {
    fn enabled(&self) -> bool;
    fn granted(&self, session: &str, origin: &str) -> bool;
    fn grant(&self, session: &str, origin: &str) -> bool;
    fn audit(&self, entry: CdpAuditEntry) -> bool;
}
