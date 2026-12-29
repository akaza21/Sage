pub use super::schema::{ARTIFACT_SERVER_INSTRUCTIONS, artifact_mcp_tools};
pub(crate) use crate::host_tools::ARTIFACT_TOOL_NAMES;

pub const ARTIFACT_MCP_FRAME_BYTES: usize = 600 * 1024;
pub fn is_artifact_tool(name: &str) -> bool {
    ARTIFACT_TOOL_NAMES.contains(&name)
}

pub fn normalize_artifact_title(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub fn artifact_slug(raw: &str, max_len: usize) -> String {
    let mut slug = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
        if slug.len() >= max_len {
            break;
        }
    }
    slug.trim_matches('-').to_owned()
}
