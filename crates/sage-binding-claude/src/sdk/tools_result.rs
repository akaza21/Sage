use serde_json::Value;

use sage_acp_core::{MessageFields, normalized_label_text, sanitize_command_summary_with_roots};
use sage_acp_protocol::{
    contract::{BoundedVec, RequiredText, SafeText},
    intent::{
        MAX_PLAN_ENTRIES, MAX_WEB_SOURCES, NormalizedPlanEntry, NormalizedPlanState, ToolCategory,
        ToolDetail, ToolExecution, WebSource,
    },
};

use super::tools::ToolSpec;

pub(in crate::sdk) fn plan_state(status: &str) -> Option<NormalizedPlanState> {
    Some(match status {
        "pending" => NormalizedPlanState::Pending,
        "in_progress" => NormalizedPlanState::InProgress,
        "completed" => NormalizedPlanState::Completed,
        "failed" => NormalizedPlanState::Failed,
        "skipped" => NormalizedPlanState::Skipped,
        _ => return None,
    })
}

pub(in crate::sdk) fn plan_entry(
    content: &str,
    active_form: Option<&str>,
    state: NormalizedPlanState,
) -> Option<NormalizedPlanEntry> {
    let running = active_form.filter(|_| state == NormalizedPlanState::InProgress);
    let label = normalized_label_text::<512>("planEntry", running.unwrap_or(content)).ok()?;
    Some(NormalizedPlanEntry { label, state })
}

pub(in crate::sdk) fn plan_entries(name: &str, input: &Value) -> Option<Vec<NormalizedPlanEntry>> {
    if name != "TodoWrite" {
        return None;
    }
    let entries = input.list("todos")?.iter().filter_map(|todo| {
        let content = todo.text("content");
        let active_form = todo.text("activeForm");
        let state = plan_state(todo.text("status")?)?;
        plan_entry(content.or(active_form)?, active_form, state)
            .filter(|_| content.is_some() || state == NormalizedPlanState::InProgress)
    });
    Some(entries.take(MAX_PLAN_ENTRIES).collect())
}

pub(in crate::sdk) fn result_text(content: Option<&Value>) -> Option<String> {
    match content? {
        Value::String(text) => Some(text.clone()),
        Value::Array(blocks) => {
            let text = blocks
                .iter()
                .filter(|block| block.text("type") == Some("text"))
                .filter_map(|block| block.text("text"))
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
    let blocks = content.and_then(Value::as_array).into_iter().flatten();
    let sources = blocks
        .filter(|block| block.text("type") == Some("image"))
        .filter_map(|block| block.object("source"))
        .filter(|source| source.text("type") == Some("base64"));
    sources
        .filter_map(|source| {
            let media_type = match source.text("media_type")? {
                "image/png" => ImageMediaType::Png,
                "image/jpeg" => ImageMediaType::Jpeg,
                "image/webp" => ImageMediaType::Webp,
                _ => return None,
            };
            sage_images::admit::admit_image_parts(media_type, source.text("data")?).ok()
        })
        .take(4)
        .collect()
}

fn command_exit_code(text: &str) -> Option<i32> {
    let code = text
        .strip_prefix("Exit code ")?
        .split(['\n', '\r'])
        .next()?;
    let digits = code.len() <= 10 && code.bytes().all(|byte| byte.is_ascii_digit());
    digits.then(|| code.parse().ok()).flatten()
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

fn label<const MAX: usize>(field: &'static str, text: Option<&str>) -> Option<SafeText<MAX>> {
    normalized_label_text(field, text?).ok()
}

pub(in crate::sdk) fn spec_execution(spec: &ToolSpec) -> ToolExecution {
    ToolExecution {
        mcp_server: label("mcpServer", spec.mcp_server.as_deref()).map(Box::new),
        detail: spec_detail(spec).map(Box::new),
        ..ToolExecution::default()
    }
}

pub(in crate::sdk) fn spec_detail(spec: &ToolSpec) -> Option<ToolDetail> {
    Some(match spec.category {
        ToolCategory::WebSearch => ToolDetail::WebSearch {
            query: label("webQuery", spec.web_search_query.as_deref())
                .or_else(|| SafeText::new("webQuery", "").ok())?,
            sources: BoundedVec::default(),
        },
        ToolCategory::Fetch => ToolDetail::WebFetch {
            url: RequiredText::new("fetchUrl", spec.fetch_url.as_deref()?.trim()).ok()?,
            title: None,
            content_type: None,
        },
        ToolCategory::Mcp => ToolDetail::Mcp {
            server: label("mcpServer", spec.mcp_server.as_deref())?,
            tool: label("mcpTool", spec.mcp_tool.as_deref())?,
            display_title: label("mcpDisplayTitle", spec.mcp_display_title.as_deref()),
            read_only: false,
        },
        ToolCategory::SwitchMode => {
            let mode_label = label("modeLabel", Some(&spec.label));
            // Z4: sanitize plan markdown with `redact_reply` (Mode::Prose) — the exact same policy
            // used by the permission card — so secrets are redacted while project paths and
            // markdown formatting (`**...**`) stay intact.
            let plan_markdown = spec
                .plan_text
                .as_deref()
                .map(str::trim)
                .filter(|plan| !plan.is_empty())
                .and_then(|plan| sage_acp_core::redact_reply("planMarkdown", plan, 65536).ok())
                .and_then(|plan| SafeText::new("planMarkdown", plan).ok());
            if mode_label.is_none() && plan_markdown.is_none() {
                return None;
            }
            ToolDetail::SwitchMode {
                mode_id: None,
                mode_label,
                plan_markdown,
            }
        }
        ToolCategory::Search => ToolDetail::Search {
            query: label("searchQuery", spec.input_detail.as_deref())?,
            match_count: None,
            truncated: false,
        },
        _ => return None,
    })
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
    for entry in tool_use_result
        .and_then(|result| result.list("results"))
        .into_iter()
        .flatten()
    {
        let items = entry.list("content").map(Vec::as_slice);
        push_json_sources(items.unwrap_or(std::slice::from_ref(entry)), &mut out);
    }
    if let Some(Value::Array(items)) = content {
        push_json_sources(items, &mut out);
    }
    if out.is_empty()
        && let Some(text) = raw_text
        && let Some(links) = text
            .find("Links: [")
            .map(|at| &text[at + "Links: ".len()..])
        && let Some(Ok(items)) = serde_json::Deserializer::from_str(links)
            .into_iter::<Vec<Value>>()
            .next()
    {
        push_json_sources(&items, &mut out);
    }
    out
}

fn push_json_sources(items: &[Value], out: &mut Vec<WebSource>) {
    for item in items {
        if out.len() >= MAX_WEB_SOURCES {
            break;
        }
        if let Some(url) = item.text("url") {
            WebSource::push_unique(out, item.text("title"), url);
        }
    }
}
