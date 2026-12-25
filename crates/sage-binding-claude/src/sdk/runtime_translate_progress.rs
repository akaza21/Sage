use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{
        ExternalId, FileChangeOperation, NormalizedPayload, SafeResourceLocation,
        TOOL_PROGRESS_BYTES, ToolCategory, ToolDetail, UnavailableResourceReason, WebSource,
    },
    lifecycle::ItemLifecycle,
};
use sage_core::limits::COMMAND_RESOURCE_LIMIT;
use sha2::{Digest, Sha256};

use super::diffs::DiffSummary;
use super::{SdkTranslator, TrackedTool, TurnIds};
use sage_acp_core::{AdapterEvent, AdapterRuntimeError, ResourceMapper};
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
    let Some(query) = (match tool.execution.detail.as_deref() {
        Some(ToolDetail::WebSearch { query, .. }) => Some(query.clone()),
        _ => tool
            .input_summary
            .as_ref()
            .and_then(|q| normalized_label_text::<512>("webQuery", q.as_str()).ok())
            .or_else(|| SafeText::new("webQuery", "").ok()),
    }) else {
        return;
    };
    if let Ok(bounded) = BoundedVec::new("webSources", sources) {
        tool.execution.detail = Some(Box::new(ToolDetail::WebSearch {
            query,
            sources: bounded,
        }));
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
        identity: &TurnIds<'_>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        self.ensure_running(identity, out)?;
        let Some(tool) = self.tools.get_mut(id) else {
            return Ok(());
        };
        if tool.state.is_terminal() {
            return Ok(());
        }
        let mut changed = false;
        if let Some(raw) = output {
            let formatted = if tool.category == ToolCategory::Execute {
                sanitized_command_output(&raw).ok()
            } else {
                sanitized_content_output(&raw).ok()
            };
            if let Some(formatted) = formatted {
                let tail = if formatted.len() > 16384 {
                    let mut start = formatted.len() - 16384;
                    while !formatted.is_char_boundary(start) {
                        start += 1;
                    }
                    &formatted[start..]
                } else {
                    formatted.as_str()
                };
                if let Ok(safe) = SafeText::<16384>::new("toolOutputTail", tail) {
                    tool.execution.output_tail = Some(safe);
                    changed = true;
                }
            }
        }
        if let Some(raw) = progress
            && let Ok(safe) = normalized_label_text::<TOOL_PROGRESS_BYTES>("toolProgress", &raw)
        {
            tool.execution.progress = Some(Box::new(safe));
            changed = true;
        }
        if changed {
            self.push_tool_event(id, ItemLifecycle::Streaming, identity, out)?;
        }
        Ok(())
    }

    pub(in crate::sdk) fn translate_plan(
        &mut self,
        entries: Vec<sage_acp_protocol::intent::NormalizedPlanEntry>,
        identity: &TurnIds<'_>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        self.ensure_running(identity, out)?;
        self.close_thought(identity, out)?;
        let key = turn_scoped_key("plan", self.turn_scope.as_deref())?;
        if !self.open_items.contains_key(key.as_str())
            && self.tracked_item_count() >= sage_core::limits::LIMITS.wire.items_per_turn as usize
        {
            return Err(AdapterRuntimeError::BatchCount);
        }
        let entries =
            BoundedVec::new("planEntries", entries).map_err(|_| AdapterRuntimeError::Frame)?;
        let payload = NormalizedPayload::PlanEntries { entries };
        self.open_items
            .insert(key.as_str().to_owned(), (key.clone(), payload.clone()));
        out.push(AdapterEvent::Item {
            id: identity.item_id(&key)?,
            lifecycle: ItemLifecycle::Streaming,
            tool_state: None,
            payload,
        });
        Ok(())
    }

    pub(in crate::sdk) fn translate_compaction(
        &mut self,
        identity: &TurnIds<'_>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        if identity.turn.is_none() {
            return Ok(());
        }
        self.ensure_running(identity, out)?;
        self.close_thought(identity, out)?;
        let idx = self.compaction_count;
        self.compaction_count = self.compaction_count.saturating_add(1);
        let key = turn_scoped_key(&format!("compact-{idx}"), self.turn_scope.as_deref())?;
        out.push(AdapterEvent::Item {
            id: identity.item_id(&key)?,
            lifecycle: ItemLifecycle::Completed,
            tool_state: None,
            payload: NormalizedPayload::CompactionNotice,
        });
        Ok(())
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
    ExternalId::new("externalItemId", final_key).map_err(|_| AdapterRuntimeError::Frame)
}

pub(super) fn map_locations(
    paths: &[String],
    resources: &dyn ResourceMapper,
) -> Result<BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>, AdapterRuntimeError> {
    let mut locs = Vec::new();
    for path in paths.iter().take(COMMAND_RESOURCE_LIMIT) {
        let loc = match resources.map_existing(path) {
            Ok(resource) => SafeResourceLocation::Resource { resource },
            Err(UnavailableResourceReason::Missing) => match resources.map_missing_display(path) {
                Some(resource) => SafeResourceLocation::Resource { resource },
                None => SafeResourceLocation::unavailable(UnavailableResourceReason::Missing),
            },
            Err(reason) => SafeResourceLocation::unavailable(reason),
        };
        if !locs.contains(&loc) {
            locs.push(loc);
        }
    }
    BoundedVec::new("toolLocations", locs).map_err(|_| AdapterRuntimeError::Frame)
}
