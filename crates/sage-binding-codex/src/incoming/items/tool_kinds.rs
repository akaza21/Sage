use serde_json::{Map, Value};

use crate::CODEX_BROWSE_TOOL_NAME;
use crate::state::command_explore::CommandExplore;
use sage_acp_core::{CURATED_BROWSE_TOOL_NAME, admit_browse_url};
use sage_acp_protocol::{
    contract::{BoundedVec, RequiredText, SafeText},
    declared_test::CommandActivity,
    intent::{
        MAX_WEB_SOURCES, SafeResourceLocation, ToolCategory, ToolDetail, ToolExecution, WebSource,
    },
    lifecycle::{ItemLifecycle, ToolState},
};

use super::super::{
    IngressError,
    support::{is_browse_alias, sanitize, text},
};
use super::presentation::{
    ToolLocations, ToolPresentationInput, bounded_label, bounded_output_summary, bounded_summary,
    declared_tool_state, lenient_tool_state, tool_with_summary, tool_with_summary_status,
};
use super::{ItemNormalization, content};

const RESULT_CLIPS: [usize; 2] = [32_768, 8_192];
const TRUNCATED: &str = "\n\u{2026} truncated";

pub(super) fn mcp_tool(
    item: &Map<String, Value>,
    lifecycle: ItemLifecycle,
) -> Result<ItemNormalization, IngressError> {
    let server = safe_name(item.get("server"));
    let tool = safe_name(item.get("tool"));
    let error = item
        .get("error")
        .and_then(Value::as_object)
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .filter(|message| !message.trim().is_empty());
    let output = match error {
        Some(message) => clipped_output(message),
        None => item
            .get("result")
            .and_then(mcp_result_text)
            .as_deref()
            .and_then(clipped_output),
    };
    let input_summary = compact_json_summary(item.get("arguments"));
    let mcp_server = server
        .filter(|_| tool.is_some())
        .map(|server| SafeText::new("mcpServer", server))
        .transpose()
        .map_err(content)?;
    let display_title = item
        .get("arguments")
        .and_then(|a| a.get("title"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| {
            SafeText::<256>::new("mcpDisplayTitle", bounded_label(Some(&sanitize(s)), "")).ok()
        });
    let read_only = item
        .get("readOnlyHint")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let detail = match (&mcp_server, tool) {
        (Some(srv), Some(tool_name)) => {
            SafeText::<128>::new("mcpTool", tool_name).ok().map(|tool| {
                Box::new(ToolDetail::Mcp {
                    server: srv.clone(),
                    tool,
                    display_title,
                    read_only,
                })
            })
        }
        _ => None,
    };
    tool_with_summary_status(ToolPresentationInput {
        category: ToolCategory::Mcp,
        label: tool.unwrap_or("MCP tool"),
        tool_state: lenient_tool_state(item, lifecycle),
        input_summary,
        output_summary: output,
        locations: BoundedVec::default(),
        command_activity: CommandActivity::Ordinary,
        execution: ToolExecution {
            mcp_server: mcp_server.map(Box::new),
            detail,
            ..Default::default()
        },
    })
}

pub(super) fn dynamic_tool(
    item: &Map<String, Value>,
    lifecycle: ItemLifecycle,
) -> Result<ItemNormalization, IngressError> {
    let raw_tool = text(item, "tool", 128)?;
    if raw_tool == CODEX_BROWSE_TOOL_NAME {
        let href = item
            .get("arguments")
            .and_then(Value::as_object)
            .and_then(|arguments| arguments.get("url"))
            .and_then(Value::as_str)
            .and_then(admit_browse_url)
            .ok_or(IngressError::Malformed)?;
        return tool_with_summary(
            item,
            lifecycle,
            ToolCategory::Fetch,
            CURATED_BROWSE_TOOL_NAME,
            Some(href),
            None,
            Default::default(),
        );
    }
    if is_browse_alias(raw_tool) {
        return Err(IngressError::UnsupportedServerRequest);
    }
    let namespace = item
        .get("namespace")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|ns| !ns.is_empty() && ns.len() <= 128 && !ns.contains('\0'));
    let display = match namespace {
        Some(ns) => format!("{ns}/{raw_tool}"),
        None => raw_tool.to_owned(),
    };
    let label = bounded_label(Some(&sanitize(&display)), "Tool");
    let input_summary = compact_json_summary(item.get("arguments"));
    let output_summary = dynamic_tool_output(item.get("contentItems"))
        .as_deref()
        .and_then(clipped_output);
    let mut tool_state = declared_tool_state(item, lifecycle);
    if item.get("success").and_then(Value::as_bool) == Some(false)
        && tool_state == ToolState::Completed
    {
        tool_state = ToolState::Failed;
    }
    tool_with_summary_status(ToolPresentationInput {
        category: ToolCategory::Other,
        label: &label,
        tool_state,
        input_summary,
        output_summary,
        locations: BoundedVec::default(),
        command_activity: CommandActivity::Ordinary,
        execution: ToolExecution::default(),
    })
}

pub(super) fn web_search(
    item: &Map<String, Value>,
    lifecycle: ItemLifecycle,
) -> Result<ItemNormalization, IngressError> {
    let action = item.get("action").and_then(Value::as_object);
    if action.and_then(|a| a.get("type")).and_then(Value::as_str) == Some("openPage") {
        return web_open_page(item, action, lifecycle);
    }
    let first_action_query = action
        .and_then(|a| a.get("queries"))
        .and_then(Value::as_array)
        .and_then(|queries| queries.iter().find_map(Value::as_str));
    let query = [
        item.get("query").and_then(Value::as_str),
        action.and_then(|a| a.get("query")).and_then(Value::as_str),
        first_action_query,
        action.and_then(|a| a.get("url")).and_then(Value::as_str),
        action
            .and_then(|a| a.get("pattern"))
            .and_then(Value::as_str),
    ]
    .into_iter()
    .flatten()
    .find(|query| !query.trim().is_empty() && !query.contains('\0'))
    .and_then(bounded_summary)
    .map(|query| bounded_label(Some(query.trim()), "Web search"));
    let results = item
        .get("results")
        .filter(|results| {
            results
                .as_array()
                .is_some_and(|results| !results.is_empty())
        })
        .and_then(|results| serde_json::to_string_pretty(results).ok())
        .as_deref()
        .and_then(clipped_output);
    let sources = parse_web_sources(item.get("results").and_then(Value::as_array));
    let detail = if query.is_some() || !sources.is_empty() {
        let q = query
            .as_deref()
            .and_then(|s| SafeText::<512>::new("webQuery", s).ok())
            .unwrap_or_else(|| SafeText::new("webQuery", "").expect("empty safe text"));
        BoundedVec::new("webSources", sources)
            .ok()
            .map(|sources| Box::new(ToolDetail::WebSearch { query: q, sources }))
    } else {
        None
    };
    tool_with_summary_status(ToolPresentationInput {
        category: ToolCategory::WebSearch,
        label: "Web search",
        tool_state: lenient_tool_state(item, lifecycle),
        input_summary: query,
        output_summary: results,
        locations: BoundedVec::default(),
        command_activity: CommandActivity::Ordinary,
        execution: ToolExecution {
            detail,
            ..Default::default()
        },
    })
}

fn web_open_page(
    item: &Map<String, Value>,
    action: Option<&Map<String, Value>>,
    lifecycle: ItemLifecycle,
) -> Result<ItemNormalization, IngressError> {
    let first_result = item
        .get("results")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(Value::as_object);
    let raw_url = action
        .and_then(|a| a.get("url"))
        .and_then(Value::as_str)
        .or_else(|| item.get("query").and_then(Value::as_str))
        .or_else(|| {
            first_result
                .and_then(|r| r.get("url"))
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|u| !u.is_empty() && !u.contains('\0'));
    let title = first_result
        .and_then(|r| r.get("title"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .and_then(|t| {
            SafeText::<256>::new("fetchTitle", bounded_label(Some(&sanitize(t)), "")).ok()
        });
    let detail = raw_url
        .and_then(|u| RequiredText::<2048>::new("fetchUrl", u).ok())
        .map(|url| {
            Box::new(ToolDetail::WebFetch {
                url,
                title,
                content_type: None,
            })
        });
    let label = match raw_url {
        Some(url) => bounded_label(Some(&format!("Fetch {}", sanitize(url))), "Fetch page"),
        None => "Fetch page".to_owned(),
    };
    tool_with_summary_status(ToolPresentationInput {
        category: ToolCategory::Fetch,
        label: &label,
        tool_state: lenient_tool_state(item, lifecycle),
        input_summary: raw_url.and_then(bounded_summary),
        output_summary: None,
        locations: BoundedVec::default(),
        command_activity: CommandActivity::Ordinary,
        execution: ToolExecution {
            detail,
            ..Default::default()
        },
    })
}

fn parse_web_sources(results: Option<&Vec<Value>>) -> Vec<WebSource> {
    let mut out = Vec::new();
    for entry in results.into_iter().flatten() {
        if out.len() >= MAX_WEB_SOURCES {
            break;
        }
        let Some(url) = entry.get("url").and_then(Value::as_str) else {
            continue;
        };
        if out.iter().any(|s: &WebSource| s.url.as_str() == url.trim()) {
            continue;
        }
        let title = entry.get("title").and_then(Value::as_str);
        if let Some(source) = WebSource::from_parts(title, url) {
            out.push(source);
        }
    }
    out
}

pub(in crate::incoming) fn explore_presentation(
    explore: Option<&CommandExplore>,
    activity: CommandActivity,
    command: Option<&str>,
    locations: &ToolLocations,
) -> (ToolCategory, String) {
    let read_path = read_path(locations);
    match explore {
        _ if activity != CommandActivity::Ordinary => {
            (ToolCategory::Execute, bounded_label(command, "Command"))
        }
        Some(CommandExplore::Read(name)) => (
            ToolCategory::Read,
            match read_path.or(name.as_deref()) {
                Some(path) => bounded_label(Some(&format!("Read {path}")), "Read files"),
                None => bounded_label(command, "Read files"),
            },
        ),
        Some(CommandExplore::Search(label)) => (
            ToolCategory::Search,
            bounded_label(Some(label), "Search files"),
        ),
        Some(CommandExplore::List(label)) => {
            (ToolCategory::List, bounded_label(Some(label), "List files"))
        }
        None => (ToolCategory::Execute, bounded_label(command, "Command")),
    }
}

pub(in crate::incoming) fn read_path(locations: &ToolLocations) -> Option<&str> {
    match locations.as_slice() {
        [SafeResourceLocation::Resource { resource }] => Some(resource.relative_path.as_str()),
        _ => None,
    }
    .filter(|path| !path.chars().any(char::is_control))
}

fn safe_name(value: Option<&Value>) -> Option<&str> {
    let name = value?.as_str()?;
    (!name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.')))
    .then_some(name)
}

fn mcp_result_text(result: &Value) -> Option<String> {
    let result = result.as_object()?;
    if let Some(structured) = result
        .get("structuredContent")
        .filter(|value| !value.is_null())
    {
        return serde_json::to_string_pretty(structured).ok();
    }
    let blocks = result.get("content")?.as_array()?;
    let parts: Vec<String> = blocks
        .iter()
        .filter_map(|block| {
            let kind = block.get("type")?.as_str()?;
            Some(match block.get("text").and_then(Value::as_str) {
                Some(text) if kind == "text" => text.to_owned(),
                _ => format!("[{} content]", bounded_label(Some(kind), "unknown")),
            })
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

fn clipped_output(text: &str) -> Option<String> {
    RESULT_CLIPS.into_iter().find_map(|limit| {
        if text.len() <= limit {
            return bounded_output_summary(text);
        }
        let mut end = limit;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        bounded_output_summary(&format!("{}{TRUNCATED}", &text[..end]))
    })
}

fn compact_json_summary(value: Option<&Value>) -> Option<String> {
    let value = value.filter(|v| !v.is_null())?;
    if value.as_object().is_some_and(Map::is_empty) {
        return None;
    }
    let raw = match value {
        Value::String(s) => s.clone(),
        other => serde_json::to_string(other).ok()?,
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        return None;
    }
    let mut end = trimmed.len().min(512);
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    let clipped = if end < trimmed.len() {
        format!("{}…", &trimmed[..end])
    } else {
        trimmed.to_owned()
    };
    bounded_summary(&clipped)
}

fn dynamic_tool_output(items: Option<&Value>) -> Option<String> {
    let parts: Vec<&str> = items?
        .as_array()?
        .iter()
        .take(32)
        .filter_map(|part| match part.get("type").and_then(Value::as_str)? {
            "inputText" => part.get("text").and_then(Value::as_str),
            "inputImage" => Some("[image]"),
            "inputAudio" => Some("[audio]"),
            _ => None,
        })
        .filter(|text| !text.trim().is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}
