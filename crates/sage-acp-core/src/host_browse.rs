use sage_acp_protocol::contract::SafeText;
use serde_json::{Map, Value};
use url::Url;

pub const CURATED_BROWSE_TOOL_NAME: &str = "_sage/browse";
pub const MAX_HARNESS_BROWSE_URL_BYTES: usize = 2048;

pub fn admit_browse_url(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw.len() > MAX_HARNESS_BROWSE_URL_BYTES
        || raw.bytes().any(|byte| byte < 32 || byte == 127)
    {
        return None;
    }
    let parsed = Url::parse(raw).ok()?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let port = parsed.port()?;
    let host = match parsed.host_str()? {
        "127.0.0.1" => "127.0.0.1",
        "::1" | "[::1]" => "[::1]",
        _ => return None,
    };
    let path = parsed.path();
    let query = parsed
        .query()
        .map(|query| format!("?{query}"))
        .unwrap_or_default();
    let fragment = parsed
        .fragment()
        .map(|fragment| format!("#{fragment}"))
        .unwrap_or_default();
    Some(format!(
        "{}://{host}:{port}{path}{query}{fragment}",
        parsed.scheme()
    ))
}

pub fn admitted_browse_href_from_tool(update: &Map<String, Value>) -> Option<String> {
    let mut candidates = Vec::new();
    if let Some(url) = update.get("url").and_then(Value::as_str) {
        candidates.push(url);
    }
    if let Some(locations) = update.get("locations").and_then(Value::as_array) {
        for location in locations.iter().take(8) {
            if let Some(url) = location.get("url").and_then(Value::as_str) {
                candidates.push(url);
            }
        }
    }
    if let Some(title) = update
        .get("title")
        .or_else(|| update.get("name"))
        .and_then(Value::as_str)
        && admit_browse_url(title).is_some()
    {
        candidates.insert(0, title);
    }
    candidates.into_iter().find_map(admit_browse_url)
}

pub fn browse_tool_summary(
    field: &'static str,
    update: &Map<String, Value>,
) -> Option<SafeText<65536>> {
    admitted_browse_href_from_tool(update).and_then(|href| SafeText::new(field, href).ok())
}
