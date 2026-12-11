use crate::transport::Frame;
use serde::{Deserialize, Deserializer, de::IgnoredAny};

#[derive(Deserialize)]
struct ResponseHeader {
    id: u64,
    #[serde(default, deserialize_with = "present")]
    method: bool,
    #[serde(default, deserialize_with = "present")]
    result: bool,
    #[serde(default, deserialize_with = "present")]
    error: bool,
}

fn present<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    IgnoredAny::deserialize(deserializer).map(|_| true)
}

/// A successful response can carry a catalog only after its binding correlates the id.
pub fn catalog_response_id(bytes: &[u8]) -> Option<u64> {
    let header: ResponseHeader = serde_json::from_slice(bytes).ok()?;
    (!header.method && header.result && !header.error).then_some(header.id)
}

pub fn response_id_for_discard(frame: &Frame) -> Option<u64> {
    let header: ResponseHeader = serde_json::from_slice(frame.as_bytes()).ok()?;
    (!header.method && (header.result || header.error)).then_some(header.id)
}
