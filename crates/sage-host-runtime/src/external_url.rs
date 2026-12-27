//! Which links an agent may open.

use sage_acp_service::AcpHostError;
use url::Url;

const MAX_EXTERNAL_URL_BYTES: usize = 2048;

/// Validates an external URL elicitation (`http://` / `https://`, no userinfo, no control chars,
/// no backslashes/UNC, <= 2048 bytes).
pub fn validate_external_url(raw: &str) -> Result<String, AcpHostError> {
    let invalid = || AcpHostError::Failed("invalid external url".into());
    if raw.len() > MAX_EXTERNAL_URL_BYTES || raw.chars().any(char::is_control) || raw.contains('\\')
    {
        return Err(invalid());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(invalid());
    }
    let parsed = Url::parse(trimmed).map_err(|_| invalid())?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.host_str().is_none()
    {
        return Err(invalid());
    }
    Ok(parsed.to_string())
}
