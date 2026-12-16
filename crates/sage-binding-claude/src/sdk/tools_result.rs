use serde_json::Value;

use sage_acp_core::{normalized_label_text, sanitize_command_summary_with_roots};
use sage_acp_protocol::{
    contract::{BoundedVec, RequiredText, SafeText},
    intent::{
        MAX_WEB_SOURCES, NormalizedPlanEntry, NormalizedPlanState, ToolCategory, ToolDetail,
        ToolExecution, WebSource,
    },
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
    let detail = spec_detail(spec).map(Box::new);
    ToolExecution {
        mcp_server,
        detail,
        ..ToolExecution::default()
    }
}

pub(in crate::sdk) fn spec_detail(spec: &ToolSpec) -> Option<ToolDetail> {
    match spec.category {
        ToolCategory::WebSearch => {
            let query = spec
                .web_search_query
                .as_deref()
                .and_then(|q| normalized_label_text::<512>("webQuery", q).ok())
                .or_else(|| SafeText::new("webQuery", "").ok())?;
            Some(ToolDetail::WebSearch {
                query,
                sources: BoundedVec::default(),
            })
        }
        ToolCategory::Fetch => {
            let url = spec
                .fetch_url
                .as_deref()
                .map(str::trim)
                .filter(|u| !u.is_empty())
                .and_then(|u| RequiredText::<2048>::new("fetchUrl", u).ok())?;
            Some(ToolDetail::WebFetch {
                url,
                title: None,
                content_type: None,
            })
        }
        ToolCategory::Mcp => {
            let server = spec
                .mcp_server
                .as_deref()
                .and_then(|s| normalized_label_text::<128>("mcpServer", s).ok())?;
            let tool = spec
                .mcp_tool
                .as_deref()
                .and_then(|t| normalized_label_text::<128>("mcpTool", t).ok())?;
            let display_title = spec
                .mcp_display_title
                .as_deref()
                .and_then(|t| normalized_label_text::<256>("mcpDisplayTitle", t).ok());
            Some(ToolDetail::Mcp {
                server,
                tool,
                display_title,
                read_only: false,
            })
        }
        ToolCategory::SwitchMode => {
            let mode_label = normalized_label_text::<128>("modeLabel", &spec.label).ok();
            // Z4: sanitize plan markdown with `redact_reply` (Mode::Prose) — the exact same policy
            // used by the permission card — so secrets are redacted while project paths and
            // markdown formatting (`**...**`) stay intact.
            let plan_markdown = spec
                .plan_text
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|s| sage_acp_core::redact_reply("planMarkdown", s, 65536).ok())
                .and_then(|s| SafeText::<65536>::new("planMarkdown", s).ok());
            (mode_label.is_some() || plan_markdown.is_some()).then_some(ToolDetail::SwitchMode {
                mode_id: None,
                mode_label,
                plan_markdown,
            })
        }
        ToolCategory::Search => {
            let query = spec
                .input_detail
                .as_deref()
                .and_then(|q| normalized_label_text::<512>("searchQuery", q).ok())?;
            Some(ToolDetail::Search {
                query,
                match_count: None,
                truncated: false,
            })
        }
        _ => None,
    }
}

pub(in crate::sdk) fn finish_exit_code(
    name: &str,
    category: ToolCategory,
    failed: bool,
    background: bool,
    raw_text: Option<&str>,
) -> Option<i32> {
    if category != ToolCategory::Execute {
        return None;
    }
    if failed {
        raw_text.and_then(command_exit_code)
    } else if !background && matches!(name, "Bash" | "PowerShell") {
        Some(0)
    } else {
        None
    }
}

pub(in crate::sdk) fn extract_web_sources(
    content: Option<&Value>,
    tool_use_result: Option<&Value>,
    raw_text: Option<&str>,
) -> Vec<WebSource> {
    let mut out = Vec::new();
    if let Some(results) = tool_use_result
        .and_then(|v| v.get("results"))
        .and_then(Value::as_array)
    {
        for entry in results {
            if let Some(items) = entry.get("content").and_then(Value::as_array) {
                push_json_sources(items, &mut out);
            } else {
                push_json_source_obj(entry, &mut out);
            }
        }
    }
    if let Some(Value::Array(items)) = content {
        push_json_sources(items, &mut out);
    }
    if out.is_empty()
        && let Some(text) = raw_text
    {
        parse_links_json_array(text, &mut out);
    }
    out
}

fn push_json_sources(items: &[Value], out: &mut Vec<WebSource>) {
    for item in items {
        if out.len() >= MAX_WEB_SOURCES {
            break;
        }
        push_json_source_obj(item, out);
    }
}

fn push_json_source_obj(item: &Value, out: &mut Vec<WebSource>) {
    if let Some(url) = item.get("url").and_then(Value::as_str) {
        WebSource::push_unique(out, item.get("title").and_then(Value::as_str), url);
    }
}

fn parse_links_json_array(text: &str, out: &mut Vec<WebSource>) {
    let Some(idx) = text.find("Links: [") else {
        return;
    };
    let slice = &text[idx + "Links: ".len()..];
    let mut stream = serde_json::Deserializer::from_str(slice).into_iter::<Vec<Value>>();
    if let Some(Ok(items)) = stream.next() {
        push_json_sources(&items, out);
    }
}
