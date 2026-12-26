use serde_json::{Map, Value};

use crate::CODEX_BROWSE_TOOL_NAME;
use crate::state::command_explore::CommandExplore;
use sage_acp_core::{CURATED_BROWSE_TOOL_NAME, MessageFields, admit_browse_url};
use sage_acp_protocol::{
    contract::{BoundedVec, RequiredText, SafeText},
    declared_test::CommandActivity,
    intent::{SafeResourceLocation, ToolCategory, ToolDetail, ToolExecution, WebSource},
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::text::clip_utf8;

use super::super::{
    IngressError,
    support::{is_browse_alias, sanitize, text},
};
use super::ItemNormalization;
use super::presentation::{
    ToolLocations, ToolRow, bounded_label, bounded_output_summary, bounded_summary,
    declared_tool_state, lenient_tool_state,
};

const RESULT_CLIPS: [usize; 2] = [32_768, 8_192];
const TRUNCATED: &str = "\n\u{2026} truncated";

pub(super) fn mcp_tool(
    item: &Map<String, Value>,
    lifecycle: ItemLifecycle,
) -> Result<ItemNormalization, IngressError> {
    let server = safe_name(item.text("server"));
    let tool = safe_name(item.text("tool"));
    let error = item
        .object("error")
        .and_then(|error| error.text("message"))
        .filter(|message| !message.trim().is_empty());
    let output = match error {
        Some(message) => clipped_output(message),
        None => item
            .get("result")
            .and_then(mcp_result_text)
            .as_deref()
            .and_then(clipped_output),
    };
    let mcp_server = server
        .filter(|_| tool.is_some())
        .map(|server| SafeText::new("mcpServer", server))
        .transpose()?;
    let display_title = item
        .object("arguments")
        .and_then(|arguments| shown_title(arguments, "mcpDisplayTitle"));
    let detail = mcp_server.clone().zip(tool).and_then(|(server, tool)| {
        Some(Box::new(ToolDetail::Mcp {
            server,
            tool: SafeText::new("mcpTool", tool).ok()?,
            display_title,
            read_only: item.flag("readOnlyHint").unwrap_or(false),
        }))
    });
    ToolRow {
        input_summary: arguments_summary(item),
        output_summary: output,
        execution: ToolExecution {
            mcp_server: mcp_server.map(Box::new),
            detail,
            ..Default::default()
        },
        ..ToolRow::new(
            ToolCategory::Mcp,
            tool.unwrap_or("MCP tool"),
            lenient_tool_state(item, lifecycle),
        )
    }
    .build()
}

pub(super) fn dynamic_tool(
    item: &Map<String, Value>,
    lifecycle: ItemLifecycle,
) -> Result<ItemNormalization, IngressError> {
    let raw_tool = text(item, "tool", 128)?;
    if raw_tool == CODEX_BROWSE_TOOL_NAME {
        let href = item
            .object("arguments")
            .and_then(|arguments| arguments.text("url"))
            .and_then(admit_browse_url)
            .ok_or(IngressError::Malformed)?;
        return ToolRow {
            input_summary: Some(href),
            ..ToolRow::new(
                ToolCategory::Fetch,
                CURATED_BROWSE_TOOL_NAME,
                declared_tool_state(item, lifecycle),
            )
        }
        .build();
    }
    if is_browse_alias(raw_tool) {
        return Err(IngressError::UnsupportedServerRequest);
    }
    let namespace = item
        .text("namespace")
        .map(str::trim)
        .filter(|ns| !ns.is_empty() && ns.len() <= 128 && !ns.contains('\0'));
    let display = match namespace {
        Some(ns) => format!("{ns}/{raw_tool}"),
        None => raw_tool.to_owned(),
    };
    let label = bounded_label(Some(&sanitize(&display)), "Tool");
    let mut tool_state = declared_tool_state(item, lifecycle);
    if item.flag("success") == Some(false) && tool_state == ToolState::Completed {
        tool_state = ToolState::Failed;
    }
    ToolRow {
        input_summary: arguments_summary(item),
        output_summary: dynamic_tool_output(item)
            .as_deref()
            .and_then(clipped_output),
        ..ToolRow::new(ToolCategory::Other, &label, tool_state)
    }
    .build()
}

pub(super) fn web_search(
    item: &Map<String, Value>,
    lifecycle: ItemLifecycle,
) -> Result<ItemNormalization, IngressError> {
    let action = item.object("action");
    let asked = |key| action.and_then(|action| action.text(key));
    let results = item.list("results").filter(|results| !results.is_empty());
    let tool_state = lenient_tool_state(item, lifecycle);
    if asked("type") == Some("openPage") {
        let first = results.and_then(|results| results[0].as_object());
        return web_open_page(item, asked("url"), first, tool_state);
    }
    let query = [
        item.text("query"),
        asked("query"),
        action
            .and_then(|action| action.list("queries"))
            .and_then(|queries| queries.iter().find_map(Value::as_str)),
        asked("url"),
        asked("pattern"),
    ]
    .into_iter()
    .flatten()
    .find(|query| !query.trim().is_empty() && !query.contains('\0'))
    .and_then(bounded_summary)
    .map(|query| bounded_label(Some(query.trim()), "Web search"));
    let mut sources = Vec::new();
    for entry in results.into_iter().flatten() {
        if let Some(url) = entry.text("url") {
            WebSource::push_unique(&mut sources, entry.text("title"), url);
        }
    }
    let output_summary = results
        .filter(|_| sources.is_empty())
        .and_then(|results| serde_json::to_string_pretty(results).ok())
        .as_deref()
        .and_then(clipped_output);
    let detail = if query.is_some() || !sources.is_empty() {
        web_search_detail(query.as_deref(), sources)
    } else {
        None
    };
    ToolRow {
        input_summary: query,
        output_summary,
        execution: ToolExecution {
            detail,
            ..Default::default()
        },
        ..ToolRow::new(ToolCategory::WebSearch, "Web search", tool_state)
    }
    .build()
}

fn web_search_detail(query: Option<&str>, sources: Vec<WebSource>) -> Option<Box<ToolDetail>> {
    Some(Box::new(ToolDetail::WebSearch {
        query: SafeText::new("webQuery", query.unwrap_or_default())
            .or_else(|_| SafeText::new("webQuery", ""))
            .ok()?,
        sources: BoundedVec::new("webSources", sources).ok()?,
    }))
}

fn web_open_page(
    item: &Map<String, Value>,
    url: Option<&str>,
    first_result: Option<&Map<String, Value>>,
    tool_state: ToolState,
) -> Result<ItemNormalization, IngressError> {
    let raw_url = url
        .or_else(|| item.text("query"))
        .or_else(|| first_result?.text("url"))
        .map(str::trim)
        .filter(|url| !url.is_empty() && !url.contains('\0'));
    let detail = raw_url
        .and_then(|url| RequiredText::new("fetchUrl", url).ok())
        .map(|url| {
            Box::new(ToolDetail::WebFetch {
                url,
                title: first_result.and_then(|first| shown_title(first, "fetchTitle")),
                content_type: None,
            })
        });
    let label = match raw_url {
        Some(url) => bounded_label(Some(&format!("Fetch {}", sanitize(url))), "Fetch page"),
        None => "Fetch page".to_owned(),
    };
    ToolRow {
        input_summary: raw_url.and_then(bounded_summary),
        execution: ToolExecution {
            detail,
            ..Default::default()
        },
        ..ToolRow::new(ToolCategory::Fetch, &label, tool_state)
    }
    .build()
}

fn shown_title(from: &Map<String, Value>, field: &'static str) -> Option<SafeText<256>> {
    let title = from
        .text("title")
        .map(str::trim)
        .filter(|title| !title.is_empty())?;
    SafeText::new(field, bounded_label(Some(&sanitize(title)), "")).ok()
}

pub(super) fn explore_presentation(
    explore: Option<&CommandExplore>,
    activity: CommandActivity,
    command: Option<&str>,
    locations: &ToolLocations,
) -> (ToolCategory, String) {
    let read_path = read_path(locations);
    match explore.filter(|_| activity == CommandActivity::Ordinary) {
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

pub(super) fn read_path(locations: &ToolLocations) -> Option<&str> {
    match locations.as_slice() {
        [SafeResourceLocation::Resource { resource }] => Some(resource.relative_path.as_str()),
        _ => None,
    }
    .filter(|path| !path.chars().any(char::is_control))
}

fn safe_name(name: Option<&str>) -> Option<&str> {
    name.filter(|name| {
        (1..=128).contains(&name.len())
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
    })
}

fn mcp_result_text(result: &Value) -> Option<String> {
    let result = result.as_object()?;
    if let Some(structured) = result
        .get("structuredContent")
        .filter(|value| !value.is_null())
    {
        return serde_json::to_string_pretty(structured).ok();
    }
    let parts: Vec<String> = result
        .list("content")?
        .iter()
        .filter_map(|block| {
            let kind = block.text("type")?;
            Some(match block.text("text") {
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
        bounded_output_summary(&format!("{}{TRUNCATED}", clip_utf8(text, limit)))
    })
}

fn arguments_summary(item: &Map<String, Value>) -> Option<String> {
    item.get("arguments")
        .filter(|value| !value.is_null())
        .and_then(sage_acp_core::compact_json)
        .and_then(|text| bounded_summary(&text))
}

fn dynamic_tool_output(item: &Map<String, Value>) -> Option<String> {
    let parts: Vec<&str> = item
        .list("contentItems")?
        .iter()
        .take(32)
        .filter_map(|part| match part.text("type")? {
            "inputText" => part.text("text"),
            "inputImage" => Some("[image]"),
            "inputAudio" => Some("[audio]"),
            _ => None,
        })
        .filter(|text| !text.trim().is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}
