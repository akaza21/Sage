use url::Url;

pub(crate) const MAX_ORIGIN_BYTES: usize = 4 * 1024;

pub(crate) fn credential_origin(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > MAX_ORIGIN_BYTES {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.origin().ascii_serialization())
}
