use serde_json::{Map, Value};

use sage_acp_core::normalized_label_text;
use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{ExternalId, FileChangeOperation, SafeResourceLocation, ToolCategory, ToolDetail},
    lifecycle::ToolState,
};
use sage_core::limits::{COMMAND_RESOURCE_LIMIT, DIFF_SIDE_BYTES_MAX};

use super::decode::category_label;
use super::diff_content::ContentOutcome;
use super::diff_records::{DiffFacts, DiffObservation, FrameState};
use super::tool_classify::raw_input_path;
use super::tool_mcp::{McpToolInfo, is_raw_mcp_title, mcp_title_tool_name};
use super::tool_snapshots::map_location;
use super::tool_web::{bounded_text, build_web_fetch_detail, build_web_search_detail};
use super::{ResourceMapper, StandardAcpTranslator, TranslationError};

pub(super) struct ToolDetailInput<'a> {
    pub id: &'a str,
    pub category: ToolCategory,
    pub update: &'a Map<String, Value>,
    pub input_summary: Option<&'a str>,
    pub mcp: Option<&'a McpToolInfo>,
}

pub(super) struct WriteCreateCtx<'a> {
    pub id: &'a ExternalId,
    pub category: ToolCategory,
    pub state: ToolState,
    pub update: &'a Map<String, Value>,
    pub frame: FrameState,
}

impl StandardAcpTranslator {
    pub(super) fn finalize_write_create(
        &mut self,
        ctx: WriteCreateCtx<'_>,
        resources: &impl ResourceMapper,
        outcome: &mut ContentOutcome,
    ) -> Result<ToolCategory, TranslationError> {
        let WriteCreateCtx {
            id,
            mut category,
            state,
            update,
            frame,
        } = ctx;
        if !self.has_pending_write(id.as_str()) {
            self.record_pending_write(id.as_str(), capture_pending_write(category, update));
        }
        if state.is_terminal() {
            let pending = self.take_pending_write(id.as_str());
            if state == ToolState::Completed
                && outcome.observed.is_empty()
                && self
                    .diff_record(&format!("{}:diff:0", id.as_str()))
                    .is_none()
                && let Some((path, content)) =
                    should_synthesize_write_create(update, pending.as_ref())
            {
                self.synthesize_created_diff(id, &path, &content, resources, frame, outcome)?;
            }
        }
        if category == ToolCategory::Edit
            && !outcome.observed.is_empty()
            && outcome
                .observed
                .iter()
                .all(|(_, obs)| obs.facts.operation == FileChangeOperation::Created)
        {
            category = ToolCategory::Create;
        }
        Ok(category)
    }

    pub(super) fn update_tool_detail(
        &mut self,
        input: ToolDetailInput<'_>,
        observed: &[(String, DiffObservation)],
        resources: &impl ResourceMapper,
    ) {
        let facts: Vec<_> = observed
            .iter()
            .map(|(k, o)| (k.clone(), o.facts.clone()))
            .collect();
        self.update_tool_detail_facts(input, &facts, resources);
    }

    pub(super) fn update_tool_detail_facts(
        &mut self,
        input: ToolDetailInput<'_>,
        observed: &[(String, DiffFacts)],
        resources: &impl ResourceMapper,
    ) {
        let tracked_mcp = self
            .tracked_mcp_tool(input.id)
            .map(|(s, t)| (s.to_owned(), t.to_owned()));
        let mcp_pair = input
            .mcp
            .map(|m| {
                (
                    m.server.as_str(),
                    m.tool_name.as_str(),
                    m.display_title.as_ref().map(SafeText::as_str),
                )
            })
            .or_else(|| {
                tracked_mcp
                    .as_ref()
                    .map(|(s, t)| (s.as_str(), t.as_str(), None))
            });
        let detail = build_tool_detail(
            &input,
            observed,
            mcp_pair,
            self.tool_detail(input.id),
            resources,
        );
        self.record_tool_detail(input.id, detail);
    }

    pub(super) fn resolve_tool_label(
        &mut self,
        id: &str,
        update: &Map<String, Value>,
        category: ToolCategory,
        mcp: Option<&McpToolInfo>,
    ) -> Result<SafeText<512>, TranslationError> {
        if category == ToolCategory::Mcp
            && let Some(info) = mcp
        {
            self.tool_labels
                .insert(id.to_owned(), info.tool_label.clone());
            return Ok(info.tool_label.clone());
        }
        if category == ToolCategory::Mcp
            && let Some(tool_name) = mcp_title_tool_name(update)
        {
            let label = normalized_label_text::<512>("toolLabel", tool_name)?;
            self.tool_labels.insert(id.to_owned(), label.clone());
            return Ok(label);
        }
        if let Some(title) = update
            .get("title")
            .and_then(Value::as_str)
            .filter(|title| !title.trim().is_empty())
            .filter(|title| {
                !(category == ToolCategory::Mcp
                    && is_raw_mcp_title(title)
                    && self.tool_labels.contains_key(id))
            })
        {
            let clean = sage_acp_core::collapse_windows_path_backslashes(title);
            let label = normalized_label_text::<512>("toolLabel", clean.as_ref())?;
            self.tool_labels.insert(id.to_owned(), label.clone());
            return Ok(label);
        }
        self.stated_or_fallback_label(id, category)
    }

    pub(super) fn stated_or_fallback_label(
        &self,
        id: &str,
        category: ToolCategory,
    ) -> Result<SafeText<512>, TranslationError> {
        if let Some(label) = self.tool_labels.get(id) {
            return Ok(label.clone());
        }
        if category == ToolCategory::Execute
            && let Some(command) = self.tool_inputs.get(id)
            && let Ok(label) = normalized_label_text::<512>("toolLabel", command.as_str())
        {
            return Ok(label);
        }
        SafeText::new("toolLabel", category_label(self.profile, category)).map_err(Into::into)
    }
}

fn capture_pending_write(
    category: ToolCategory,
    update: &Map<String, Value>,
) -> Option<(String, String)> {
    if !matches!(category, ToolCategory::Edit | ToolCategory::Create) {
        return None;
    }
    let input = update.get("rawInput")?.as_object()?;
    if ["oldString", "oldText", "Target", "old_string"]
        .iter()
        .any(|k| input.contains_key(*k))
    {
        return None;
    }
    let path = raw_input_path(update)?;
    let content = input
        .get("content")
        .or_else(|| input.get("Content"))
        .and_then(Value::as_str)?;
    (content.len() <= DIFF_SIDE_BYTES_MAX).then(|| (path.to_owned(), content.to_owned()))
}

fn should_synthesize_write_create(
    update: &Map<String, Value>,
    pending_write: Option<&(String, String)>,
) -> Option<(String, String)> {
    let (saved_path, content) = pending_write?;
    let meta = update
        .get("rawOutput")
        .and_then(|v| v.get("metadata"))
        .and_then(Value::as_object);
    if meta.and_then(|m| m.get("exists")).and_then(Value::as_bool) != Some(false) {
        return None;
    }
    let path = meta
        .and_then(|m| m.get("filepath").or_else(|| m.get("filePath")))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(saved_path.as_str());
    Some((path.to_owned(), content.clone()))
}

fn build_tool_detail(
    input: &ToolDetailInput<'_>,
    observed: &[(String, DiffFacts)],
    mcp: Option<(&str, &str, Option<&str>)>,
    previous: Option<&ToolDetail>,
    resources: &impl ResourceMapper,
) -> Option<ToolDetail> {
    match input.category {
        ToolCategory::WebSearch => {
            build_web_search_detail(input.update, input.input_summary, previous)
        }
        ToolCategory::Fetch => build_web_fetch_detail(input.update, previous),
        ToolCategory::Read => build_read_detail(input.update, previous),
        ToolCategory::Search => build_search_detail(input.update, input.input_summary, previous),
        ToolCategory::Edit | ToolCategory::Create | ToolCategory::Delete | ToolCategory::Move => {
            build_file_change_detail(input.category, input.update, observed, resources)
                .or_else(|| previous.cloned())
        }
        ToolCategory::Mcp => build_mcp_detail(mcp, previous),
        _ => previous.cloned(),
    }
}

fn build_read_detail(
    update: &Map<String, Value>,
    previous: Option<&ToolDetail>,
) -> Option<ToolDetail> {
    let display = update
        .get("rawOutput")
        .and_then(|v| v.pointer("/metadata/display"))
        .and_then(Value::as_object);
    let input = update.get("rawInput").and_then(Value::as_object);
    let pick_u32 = |map: Option<&Map<String, Value>>, keys: &[&str]| -> Option<u32> {
        keys.iter()
            .find_map(|k| map?.get(*k).and_then(Value::as_u64))
            .and_then(|n| u32::try_from(n).ok())
    };
    let line_start = pick_u32(display, &["lineStart", "startLine"])
        .or_else(|| pick_u32(input, &["StartLine", "start_line", "offset"]));
    let line_end = pick_u32(display, &["lineEnd", "endLine"])
        .or_else(|| pick_u32(input, &["EndLine", "end_line"]));
    if line_start.is_none() && line_end.is_none() {
        return previous.cloned();
    }
    Some(ToolDetail::Read {
        line_start,
        line_end,
    })
}

fn build_search_detail(
    update: &Map<String, Value>,
    input_summary: Option<&str>,
    previous: Option<&ToolDetail>,
) -> Option<ToolDetail> {
    let prev = match previous {
        Some(ToolDetail::Search {
            query,
            match_count,
            truncated,
        }) => Some((query, *match_count, *truncated)),
        _ => None,
    };
    let input = update.get("rawInput").and_then(Value::as_object);
    let query = input
        .and_then(|m| {
            ["pattern", "Pattern", "query", "Query"]
                .iter()
                .find_map(|k| m.get(*k).and_then(Value::as_str))
        })
        .or(input_summary)
        .and_then(|q| bounded_text::<512>("searchQuery", q))
        .or_else(|| prev.map(|(q, _, _)| q.clone()))?;
    let meta = update
        .get("rawOutput")
        .and_then(|v| v.get("metadata"))
        .and_then(Value::as_object);
    let match_count = meta
        .and_then(|m| m.get("matches"))
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .or_else(|| prev.and_then(|(_, m, _)| m));
    let truncated = meta
        .and_then(|m| m.get("truncated"))
        .and_then(Value::as_bool)
        .unwrap_or_else(|| prev.is_some_and(|(_, _, t)| t));
    Some(ToolDetail::Search {
        query,
        match_count,
        truncated,
    })
}

fn move_original_resources(
    update: &Map<String, Value>,
    resources: &impl ResourceMapper,
) -> BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT> {
    let Some(input) = update.get("rawInput").and_then(Value::as_object) else {
        return BoundedVec::default();
    };
    let mut originals = Vec::new();
    for key in [
        "old_path",
        "oldPath",
        "source",
        "source_path",
        "sourcePath",
        "SourcePath",
        "from",
        "src",
    ] {
        if let Some(raw) = input
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            originals.push(map_location(raw, resources));
            break;
        }
    }
    BoundedVec::new("moveOriginalResources", originals).unwrap_or_default()
}

fn build_file_change_detail(
    category: ToolCategory,
    update: &Map<String, Value>,
    observed: &[(String, DiffFacts)],
    resources: &impl ResourceMapper,
) -> Option<ToolDetail> {
    let original_resources = if category == ToolCategory::Move {
        move_original_resources(update, resources)
    } else {
        BoundedVec::default()
    };
    if let Some((_, first)) = observed.first() {
        let (mut additions, mut deletions) = (None::<u64>, None::<u64>);
        for (_, facts) in observed {
            if let Some(a) = facts.additions {
                additions = Some(additions.unwrap_or(0).saturating_add(a));
            }
            if let Some(d) = facts.deletions {
                deletions = Some(deletions.unwrap_or(0).saturating_add(d));
            }
        }
        return Some(ToolDetail::FileChange {
            operation: first.operation,
            additions,
            deletions,
            preview_hunk: None,
            original_resources,
        });
    }
    if category == ToolCategory::Move && !original_resources.as_slice().is_empty() {
        return Some(ToolDetail::FileChange {
            operation: FileChangeOperation::Updated,
            additions: None,
            deletions: None,
            preview_hunk: None,
            original_resources,
        });
    }
    None
}

fn build_mcp_detail(
    mcp: Option<(&str, &str, Option<&str>)>,
    previous: Option<&ToolDetail>,
) -> Option<ToolDetail> {
    let (server_str, tool_str, title_str) = mcp?;
    let prev_title = match previous {
        Some(ToolDetail::Mcp { display_title, .. }) => display_title.clone(),
        _ => None,
    };
    let display_title = title_str
        .and_then(|t| normalized_label_text::<256>("mcpTitle", t).ok())
        .or(prev_title);
    Some(ToolDetail::Mcp {
        server: normalized_label_text::<128>("mcpServer", server_str).ok()?,
        tool: normalized_label_text::<128>("mcpTool", tool_str).ok()?,
        display_title,
        read_only: false,
    })
}
