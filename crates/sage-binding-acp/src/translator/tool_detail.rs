use serde_json::{Value, json};

use sage_acp_core::{MessageFields, collapse_windows_path_backslashes, normalized_label_text};
use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{FileChangeOperation, ToolCategory, ToolDetail},
    lifecycle::ToolState,
};
use sage_core::limits::DIFF_SIDE_BYTES_MAX;

use super::decode::{Locations, category_label, first_field, first_string, first_text};
use super::diff_content::{ContentOutcome, ToolFrame};
use super::tool_classify::raw_input_path;
use super::tool_mcp::{McpToolInfo, is_raw_mcp_title, mcp_title_tool_name};
use super::tool_snapshots::map_location;
use super::tool_web::{bounded_text, build_web_fetch_detail, build_web_search_detail};
use super::{Fields, ResourceMapper, StandardAcpTranslator, TranslationError};

impl StandardAcpTranslator {
    pub(super) fn finalize_write_create(
        &mut self,
        frame: &ToolFrame<'_, impl ResourceMapper>,
        category: ToolCategory,
        outcome: &mut ContentOutcome,
    ) -> Result<ToolCategory, TranslationError> {
        let id = frame.id.as_str();
        self.record_pending_write(id, || capture_pending_write(category, frame.update));
        if frame.state.is_terminal() {
            let pending = self.take_pending_write(id);
            if frame.state == ToolState::Completed
                && outcome.observed.is_empty()
                && !self.turn.diffs.contains_key(&format!("{id}:diff:0"))
                && let Some((path, content)) = pending
                && let Some(entry) = created_file_entry(frame.update, &path, &content)
            {
                self.diff_events(frame, 0, &entry, outcome)?;
            }
        }
        let mut operations = outcome
            .observed
            .iter()
            .map(|(_, seen)| seen.facts.operation);
        let created = !outcome.observed.is_empty()
            && operations.all(|operation| operation == FileChangeOperation::Created);
        Ok(match category {
            ToolCategory::Edit if created => ToolCategory::Create,
            _ => category,
        })
    }

    pub(super) fn update_tool_detail(
        &mut self,
        frame: &ToolFrame<'_, impl ResourceMapper>,
        category: ToolCategory,
        mcp: Option<&McpToolInfo>,
        operation: Option<FileChangeOperation>,
    ) {
        let id = frame.id.as_str();
        let record = self.record(id);
        let input = record.and_then(|record| record.input.as_ref().map(SafeText::as_str));
        let previous = record.and_then(|record| record.detail.as_ref());
        let update = frame.update;
        let detail = match category {
            ToolCategory::WebSearch => build_web_search_detail(update, input, previous),
            ToolCategory::Fetch => build_web_fetch_detail(update, previous),
            ToolCategory::Read => build_read_detail(update),
            ToolCategory::Search => build_search_detail(update, input, previous),
            ToolCategory::Edit | ToolCategory::Create | ToolCategory::Delete => {
                operation.map(|operation| file_change_detail(operation, Locations::default()))
            }
            ToolCategory::Move => {
                let originals = move_original_resources(update, frame.resources);
                let moved = !originals.as_slice().is_empty();
                operation
                    .or(moved.then_some(FileChangeOperation::Updated))
                    .map(|operation| file_change_detail(operation, originals))
            }
            ToolCategory::Mcp => match mcp {
                Some(info) => build_mcp_detail(
                    info.server.as_str(),
                    info.tool_name.as_str(),
                    info.display_title.as_ref().map(SafeText::as_str),
                    previous,
                ),
                None => self
                    .tracked_mcp_tool(id)
                    .and_then(|(server, tool)| build_mcp_detail(server, tool, None, previous)),
            },
            _ => None,
        };
        if detail.is_some() {
            self.record_mut(id).detail = detail;
        }
    }

    pub(super) fn resolve_tool_label(
        &mut self,
        id: &str,
        update: &Fields,
        category: ToolCategory,
        mcp: Option<&McpToolInfo>,
    ) -> Result<SafeText<512>, TranslationError> {
        let is_mcp = category == ToolCategory::Mcp;
        let labelled = self.record(id).is_some_and(|record| record.label.is_some());
        let label = if let Some(info) = mcp.filter(|_| is_mcp) {
            info.tool_label.clone()
        } else if let Some(name) = mcp_title_tool_name(update).filter(|_| is_mcp) {
            normalized_label_text("toolLabel", name)?
        } else if let Some(title) = update.text("title").filter(|title| {
            !title.trim().is_empty() && !(is_mcp && labelled && is_raw_mcp_title(title))
        }) {
            normalized_label_text("toolLabel", &collapse_windows_path_backslashes(title))?
        } else {
            return self.stated_or_fallback_label(id, category);
        };
        self.record_mut(id).label = Some(label.clone());
        Ok(label)
    }

    pub(super) fn stated_or_fallback_label(
        &self,
        id: &str,
        category: ToolCategory,
    ) -> Result<SafeText<512>, TranslationError> {
        let record = self.record(id);
        if let Some(label) = record.and_then(|record| record.label.as_ref()) {
            return Ok(label.clone());
        }
        let command = record.and_then(|record| record.input.as_ref());
        if let Some(command) = command.filter(|_| category == ToolCategory::Execute)
            && let Ok(label) = normalized_label_text("toolLabel", command.as_str())
        {
            return Ok(label);
        }
        Ok(SafeText::new(
            "toolLabel",
            category_label(self.profile, category),
        )?)
    }
}

fn capture_pending_write(category: ToolCategory, update: &Fields) -> Option<(String, String)> {
    let input = update.object("rawInput")?;
    let replaces_text = ["oldString", "oldText", "Target", "old_string"];
    if !matches!(category, ToolCategory::Edit | ToolCategory::Create)
        || first_field(input, &replaces_text).is_some()
    {
        return None;
    }
    let path = raw_input_path(update)?;
    let content = first_field(input, &["content", "Content"])?.as_str()?;
    (content.len() <= DIFF_SIDE_BYTES_MAX).then(|| (path.to_owned(), content.to_owned()))
}

fn output_metadata(update: &Fields) -> Option<&Fields> {
    update.get("rawOutput")?.object("metadata")
}

fn created_file_entry(update: &Fields, path: &str, content: &str) -> Option<Value> {
    let meta = output_metadata(update).filter(|meta| meta.flag("exists") == Some(false))?;
    let path = first_field(meta, &["filepath", "filePath"])
        .and_then(Value::as_str)
        .filter(|path| !path.trim().is_empty())
        .unwrap_or(path);
    Some(json!({ "type": "diff", "path": path, "newText": content }))
}

fn build_read_detail(update: &Fields) -> Option<ToolDetail> {
    let display = output_metadata(update).and_then(|meta| meta.object("display"));
    let input = update.object("rawInput");
    let line = |map: Option<&Fields>, keys: &[&str]| -> Option<u32> {
        let stated = keys.iter().find_map(|key| map?.number(key))?;
        stated.try_into().ok()
    };
    let line_start = line(display, &["lineStart", "startLine"])
        .or_else(|| line(input, &["StartLine", "start_line", "offset"]));
    let line_end =
        line(display, &["lineEnd", "endLine"]).or_else(|| line(input, &["EndLine", "end_line"]));
    (line_start.is_some() || line_end.is_some()).then_some(ToolDetail::Read {
        line_start,
        line_end,
    })
}

fn build_search_detail(
    update: &Fields,
    input_summary: Option<&str>,
    previous: Option<&ToolDetail>,
) -> Option<ToolDetail> {
    let (earlier_query, earlier_count, earlier_truncated) = match previous {
        Some(ToolDetail::Search {
            query,
            match_count,
            truncated,
        }) => (Some(query), *match_count, *truncated),
        _ => (None, None, false),
    };
    let query = update
        .object("rawInput")
        .and_then(|input| first_string(input, &["pattern", "Pattern", "query", "Query"]))
        .or(input_summary)
        .and_then(|query| bounded_text("searchQuery", query))
        .or_else(|| earlier_query.cloned())?;
    let meta = output_metadata(update);
    let matches = meta.and_then(|meta| meta.number("matches")?.try_into().ok());
    let truncated = meta.and_then(|meta| meta.flag("truncated"));
    Some(ToolDetail::Search {
        query,
        match_count: matches.or(earlier_count),
        truncated: truncated.unwrap_or(earlier_truncated),
    })
}

fn move_original_resources(update: &Fields, resources: &impl ResourceMapper) -> Locations {
    let original = update.object("rawInput").and_then(|input| {
        first_text(
            input,
            &[
                "old_path",
                "oldPath",
                "source",
                "source_path",
                "sourcePath",
                "SourcePath",
                "from",
                "src",
            ],
        )
    });
    let originals = original.map(|path| map_location(path, resources));
    BoundedVec::new("moveOriginalResources", Vec::from_iter(originals)).unwrap_or_default()
}

fn file_change_detail(operation: FileChangeOperation, original_resources: Locations) -> ToolDetail {
    ToolDetail::FileChange {
        operation,
        additions: None,
        deletions: None,
        preview_hunk: None,
        original_resources,
    }
}

fn build_mcp_detail(
    server: &str,
    tool: &str,
    title: Option<&str>,
    previous: Option<&ToolDetail>,
) -> Option<ToolDetail> {
    let earlier_title = match previous {
        Some(ToolDetail::Mcp { display_title, .. }) => display_title.clone(),
        _ => None,
    };
    Some(ToolDetail::Mcp {
        server: normalized_label_text("mcpServer", server).ok()?,
        tool: normalized_label_text("mcpTool", tool).ok()?,
        display_title: title
            .and_then(|title| normalized_label_text("mcpTitle", title).ok())
            .or(earlier_title),
        read_only: false,
    })
}
