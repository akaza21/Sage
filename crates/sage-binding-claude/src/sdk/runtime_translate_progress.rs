use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{
        ExternalId, FileChangeOperation, NormalizedPayload, SafeResourceLocation, SafeResourceRef,
        TOOL_PROGRESS_BYTES, ToolCategory, ToolDetail, UnavailableResourceReason, WebSource,
    },
    lifecycle::ItemLifecycle,
};
use sage_core::limits::COMMAND_RESOURCE_LIMIT;
use sha2::{Digest, Sha256};

use super::diffs::DiffSummary;
use super::{SdkTranslator, TrackedTool, Turn};
use sage_acp_core::{AdapterRuntimeError, OrAdapterError, ResourceMapper};
use sage_acp_core::{normalized_label_text, sanitized_command_output, sanitized_content_output};

pub(super) fn apply_file_change_detail(tool: &mut TrackedTool, diff: DiffSummary, is_create: bool) {
    let operation = if is_create {
        FileChangeOperation::Created
    } else {
        diff.operation
    };
    if operation == FileChangeOperation::Created && tool.category == ToolCategory::Edit {
        tool.category = ToolCategory::Create;
    } else if operation == FileChangeOperation::Updated && tool.category == ToolCategory::Create {
        tool.category = ToolCategory::Edit;
    }
    tool.execution.detail = Some(Box::new(ToolDetail::FileChange {
        operation,
        additions: diff.additions,
        deletions: diff.deletions,
        preview_hunk: None,
        original_resources: BoundedVec::default(),
    }));
}

pub(super) fn apply_web_sources_detail(tool: &mut TrackedTool, sources: Vec<WebSource>) {
    if tool.category != ToolCategory::WebSearch || sources.is_empty() {
        return;
    }
    let query = match tool.execution.detail.as_deref() {
        Some(ToolDetail::WebSearch { query, .. }) => Ok(query.clone()),
        _ => {
            let input = tool
                .input_summary
                .as_ref()
                .map_or("", |input| input.as_str());
            normalized_label_text("webQuery", input)
        }
    };
    if let (Ok(query), Ok(sources)) = (query, BoundedVec::new("webSources", sources)) {
        tool.execution.detail = Some(Box::new(ToolDetail::WebSearch { query, sources }));
    }
}

pub(super) fn apply_display_title(tool: &mut TrackedTool, display_title: Option<&str>) {
    let Some(title) = display_title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| normalized_label_text::<256>("mcpDisplayTitle", s).ok())
    else {
        return;
    };
    if let Some(ToolDetail::Mcp { display_title, .. }) = tool.execution.detail.as_deref_mut() {
        *display_title = Some(title);
    }
}

fn has_plan(tool: &TrackedTool) -> bool {
    matches!(
        tool.execution.detail.as_deref(),
        Some(ToolDetail::SwitchMode {
            plan_markdown: Some(_),
            ..
        })
    )
}

impl SdkTranslator {
    pub(in crate::sdk) fn can_enrich_tracked_tool(
        &self,
        id: &str,
        input: &serde_json::Value,
    ) -> bool {
        !input.is_null()
            && self.tools.get(id).is_some_and(|existing| {
                !existing.state.is_terminal()
                    && existing.locations.is_empty()
                    && existing.input_summary.is_none()
                    && !has_plan(existing)
                    && !self.diffs.has_for_tool(id)
            })
    }

    pub(in crate::sdk) fn translate_tool_progress(
        &mut self,
        id: &str,
        output: Option<String>,
        progress: Option<String>,
        turn: &mut Turn<'_>,
    ) -> Result<(), AdapterRuntimeError> {
        self.ensure_running(turn)?;
        let Some(tool) = self
            .tools
            .get_mut(id)
            .filter(|tool| !tool.state.is_terminal())
        else {
            return Ok(());
        };
        let shown = output.and_then(|raw| {
            let text = tool_output(tool.category, &raw)?;
            let mut tail = text.len().saturating_sub(16_384)..=text.len();
            let start = tail.find(|at| text.is_char_boundary(*at))?;
            SafeText::new("toolOutputTail", &text[start..]).ok()
        });
        let step = progress.and_then(|raw| {
            normalized_label_text::<TOOL_PROGRESS_BYTES>("toolProgress", &raw).ok()
        });
        if shown.is_none() && step.is_none() {
            return Ok(());
        }
        tool.execution.output_tail = shown.or(tool.execution.output_tail.take());
        tool.execution.progress = step.map(Box::new).or(tool.execution.progress.take());
        self.push_tool_event(id, ItemLifecycle::Streaming, turn)
    }

    pub(in crate::sdk) fn translate_plan(
        &mut self,
        entries: Vec<sage_acp_protocol::intent::NormalizedPlanEntry>,
        turn: &mut Turn<'_>,
    ) -> Result<(), AdapterRuntimeError> {
        self.ensure_running(turn)?;
        self.close_thought(turn)?;
        let key = self.scoped("plan")?;
        if !self.replies.is_open(key.as_str()) {
            self.has_room_for_an_item()?;
        }
        let entries = BoundedVec::new("planEntries", entries).or_frame()?;
        let payload = NormalizedPayload::PlanEntries { entries };
        self.replies.remember(&key, &payload);
        turn.item(&key, ItemLifecycle::Streaming, None, payload)
    }

    pub(in crate::sdk) fn translate_compaction(
        &mut self,
        turn: &mut Turn<'_>,
    ) -> Result<(), AdapterRuntimeError> {
        if !turn.is_open() {
            return Ok(());
        }
        self.ensure_running(turn)?;
        self.close_thought(turn)?;
        let key = self.scoped(&format!("compact-{}", self.compaction_count))?;
        self.compaction_count += 1;
        let notice = NormalizedPayload::CompactionNotice;
        turn.item(&key, ItemLifecycle::Completed, None, notice)
    }
}

pub(super) fn tool_output(category: ToolCategory, raw: &str) -> Option<String> {
    if category == ToolCategory::Execute {
        sanitized_command_output(raw).ok()
    } else {
        sanitized_content_output(raw).ok()
    }
}

pub(super) fn turn_scoped_key(
    key: &str,
    scope: Option<&str>,
) -> Result<ExternalId, AdapterRuntimeError> {
    let scoped = match scope {
        Some(scope) => format!("{key}:{scope}"),
        None => key.to_owned(),
    };
    let final_key = if scoped.len() <= 512 {
        scoped
    } else {
        format!("item:{:x}", Sha256::digest(scoped.as_bytes()))
    };
    ExternalId::new("externalItemId", final_key).or_frame()
}

pub(super) fn map_locations(
    paths: &[String],
    resources: &dyn ResourceMapper,
) -> Result<BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>, AdapterRuntimeError> {
    let mut locations = Vec::new();
    for path in paths.iter().take(COMMAND_RESOURCE_LIMIT) {
        let location = shown_resource(path, resources);
        if !locations.contains(&location) {
            locations.push(location);
        }
    }
    BoundedVec::new("toolLocations", locations).or_frame()
}

pub(super) fn shown_resource(path: &str, resources: &dyn ResourceMapper) -> SafeResourceLocation {
    let missing = UnavailableResourceReason::Missing;
    located(match resources.map_existing(path) {
        Err(reason) if reason == missing => resources.map_missing_display(path).ok_or(missing),
        found => found,
    })
}

pub(super) fn located(
    found: Result<SafeResourceRef, UnavailableResourceReason>,
) -> SafeResourceLocation {
    found.map_or_else(SafeResourceLocation::unavailable, |resource| {
        SafeResourceLocation::Resource { resource }
    })
}
