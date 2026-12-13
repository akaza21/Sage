use serde_json::Value;

use sage_acp_core::{normalized_label_text, sanitize_command_summary_with_roots};
use sage_acp_protocol::{
    contract::SafeText,
    intent::{NormalizedPlanEntry, NormalizedPlanState, ToolExecution},
};

use super::tools::ToolSpec;

pub(in crate::sdk) fn plan_entries(name: &str, input: &Value) -> Option<Vec<NormalizedPlanEntry>> {
    if name != "TodoWrite" {
        return None;
    }
    let entries = input
        .get("todos")?
        .as_array()?
        .iter()
        .filter_map(|todo| {
            let state = match todo.get("status")?.as_str()? {
                "pending" => NormalizedPlanState::Pending,
                "in_progress" => NormalizedPlanState::InProgress,
                "completed" => NormalizedPlanState::Completed,
                "failed" => NormalizedPlanState::Failed,
                "skipped" => NormalizedPlanState::Skipped,
                _ => return None,
            };
            let content = match todo.get("activeForm").and_then(Value::as_str) {
                Some(active) if state == NormalizedPlanState::InProgress => active,
                _ => todo.get("content")?.as_str()?,
            };
            let label = normalized_label_text::<512>("planEntry", content).ok()?;
            Some(NormalizedPlanEntry { label, state })
        })
        .take(sage_acp_protocol::intent::MAX_PLAN_ENTRIES)
        .collect::<Vec<_>>();
    Some(entries)
}

pub(in crate::sdk) fn result_text(content: Option<&Value>) -> Option<String> {
    match content? {
        Value::String(text) => Some(text.clone()),
        Value::Array(blocks) => {
            let text = blocks
                .iter()
                .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n");
            (!text.is_empty()).then_some(text)
        }
        _ => None,
    }
}

pub(in crate::sdk) fn result_images(
    content: Option<&Value>,
) -> Vec<sage_acp_protocol::intent::NormalizedPayload> {
    use sage_acp_protocol::intent::ImageMediaType;
    let Some(Value::Array(blocks)) = content else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for block in blocks {
        if out.len() >= 4 {
            break;
        }
        if block.get("type").and_then(Value::as_str) != Some("image") {
            continue;
        }
        let Some(source) = block.get("source").and_then(Value::as_object) else {
            continue;
        };
        if source.get("type").and_then(Value::as_str) != Some("base64") {
            continue;
        }
        let media_type = match source.get("media_type").and_then(Value::as_str) {
            Some("image/png") => ImageMediaType::Png,
            Some("image/jpeg") => ImageMediaType::Jpeg,
            Some("image/webp") => ImageMediaType::Webp,
            _ => continue,
        };
        let Some(data) = source.get("data").and_then(Value::as_str) else {
            continue;
        };
        if let Ok(payload) = sage_images::admit::admit_image_parts(media_type, data) {
            out.push(payload);
        }
    }
    out
}

pub(in crate::sdk) fn command_exit_code(text: &str) -> Option<i32> {
    let rest = text.strip_prefix("Exit code ")?;
    let digits = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    if !(1..=10).contains(&digits)
        || !matches!(rest.as_bytes().get(digits), None | Some(b'\n' | b'\r'))
    {
        return None;
    }
    rest[..digits]
        .parse::<i64>()
        .ok()
        .and_then(|code| i32::try_from(code).ok())
}

pub(in crate::sdk) fn spec_input_summary(
    spec: &ToolSpec,
    roots: &[&std::path::Path],
) -> Option<SafeText<65536>> {
    spec.command
        .as_deref()
        .or(spec.web_search_query.as_deref())
        .or(spec.input_detail.as_deref())
        .and_then(|raw| sanitize_command_summary_with_roots(raw, roots).ok())
        .and_then(|s| SafeText::new("toolInput", s.as_str().trim()).ok())
        .filter(|s| !s.as_str().is_empty())
}

pub(in crate::sdk) fn spec_execution(spec: &ToolSpec) -> ToolExecution {
    let mcp_server = spec
        .mcp_server
        .as_deref()
        .and_then(|s| normalized_label_text::<128>("mcpServer", s).ok())
        .map(Box::new);
    ToolExecution {
        mcp_server,
        ..ToolExecution::default()
    }
}
