//! Helpers for mapping `sage-agents` MCP spawn/message tool calls onto
//! `ToolPresentation::Subagent { origin: SageRun, .. }`.

use sage_acp_core::is_agents_tool;

pub(super) fn is_agents_spawn_or_message(raw_name: &str) -> bool {
    let trimmed = raw_name.trim();
    is_agents_tool(trimmed)
        && (trimmed.ends_with("sage_spawn_subthread")
            || trimmed.ends_with("sage_message_subthread"))
}

pub(super) fn is_agents_message(raw_name: &str) -> bool {
    let trimmed = raw_name.trim();
    is_agents_tool(trimmed) && trimmed.ends_with("sage_message_subthread")
}

fn extract_json_str(raw: Option<&str>, paths: &[&[&str]]) -> Option<String> {
    let text = raw?.trim();
    if !text.starts_with('{') {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_str(text).ok()?;
    for path in paths {
        let mut cursor = &parsed;
        for &key in *path {
            cursor = match cursor.get(key) {
                Some(v) => v,
                None => {
                    cursor = &serde_json::Value::Null;
                    break;
                }
            };
        }
        if let Some(val) = cursor.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return Some(val.to_owned());
        }
    }
    None
}

pub(super) fn extract_subthread_id(output: Option<&str>, input: Option<&str>) -> Option<String> {
    extract_json_str(
        output,
        &[
            &["structuredContent", "subthread", "subthreadId"],
            &["subthread", "subthreadId"],
            &["subthreadId"],
        ],
    )
    .or_else(|| extract_json_str(input, &[&["subthreadId"]]))
}

pub(super) fn extract_subthread_title(
    raw_name: &str,
    input: Option<&str>,
    output: Option<&str>,
) -> Option<String> {
    let title = extract_json_str(input, &[&["title"]]).or_else(|| {
        extract_json_str(
            output,
            &[
                &["structuredContent", "subthread", "title"],
                &["subthread", "title"],
            ],
        )
    });
    if is_agents_message(raw_name) {
        let target = title.as_deref().unwrap_or("sub-agent");
        return Some(format!("Sent follow-up to {target}"));
    }
    title
}
