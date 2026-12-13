use std::collections::BTreeSet;

use serde_json::{Map, Value};

use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{
        ExternalId, FileChangeOperation, MAX_PLAN_ENTRIES, NormalizedPayload, NormalizedPlanEntry,
        NormalizedPlanState, SafeResourceLocation, ToolCategory,
    },
    lifecycle::ItemLifecycle,
};
use sage_core::limits::COMMAND_RESOURCE_LIMIT;

use super::collaboration::CollaborationState;
use super::diff_records::DiffObservation;
use super::{
    AdapterEvent, MAX_TRACKED_TOOLS, ResourceMapper, StandardAcpTranslator, TranslationError,
};
use sage_acp_core::normalized_label_text;

#[derive(Debug, Default)]
pub(super) struct StructuralToolState {
    plan_tools: BTreeSet<String>,
    last_plan: Option<NormalizedPayload>,
    pub(super) collaborations: CollaborationState,
}

impl StructuralToolState {
    pub(super) fn collaboration_count(&self) -> usize {
        self.collaborations.count()
    }

    pub(super) fn clear(&mut self) {
        self.plan_tools.clear();
        self.last_plan = None;
        self.collaborations.clear();
    }
}

pub(super) struct McpToolInfo {
    pub(super) server: SafeText<128>,
    pub(super) tool_label: SafeText<512>,
}

pub(super) fn verified_write_file(
    update: &Map<String, Value>,
    resources: &impl ResourceMapper,
) -> bool {
    if update.get("kind").and_then(Value::as_str) != Some("write") {
        return false;
    }
    let mapped_location = update
        .get("locations")
        .and_then(Value::as_array)
        .filter(|locations| locations.len() == 1)
        .and_then(|locations| locations[0].get("path"))
        .and_then(Value::as_str)
        .is_some_and(|path| resources.map_existing(path).is_ok());
    let mapped_diff = update
        .get("content")
        .and_then(Value::as_array)
        .filter(|content| content.len() == 1)
        .and_then(|content| content[0].as_object())
        .filter(|content| content.get("type").and_then(Value::as_str) == Some("diff"))
        .and_then(|content| content.get("path"))
        .and_then(Value::as_str)
        .is_some_and(|path| resources.map_existing(path).is_ok());
    mapped_location || mapped_diff
}

pub(super) fn file_action_label(
    update: &Map<String, Value>,
    category: ToolCategory,
    locations: &BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>,
    observed: &[(String, DiffObservation)],
    resources: &impl ResourceMapper,
) -> Result<Option<SafeText<512>>, TranslationError> {
    if category == ToolCategory::Execute {
        return Ok(None);
    }
    let (operation, location) = if observed.len() == 1 {
        let facts = &observed[0].1.facts;
        let location = match resources.map_existing(&facts.native_path) {
            Ok(resource) => SafeResourceLocation::Resource { resource },
            Err(reason) => SafeResourceLocation::unavailable(reason),
        };
        (facts.operation, location)
    } else if observed.is_empty() && locations.as_slice().len() == 1 {
        if category == ToolCategory::Read {
            return match read_location_label(&locations.as_slice()[0], update) {
                Some(label) => Ok(Some(SafeText::new("toolLabel", label)?)),
                None => Ok(None),
            };
        }
        let operation = match update.get("kind").and_then(Value::as_str) {
            Some("write") => FileChangeOperation::Created,
            Some("edit") if category == ToolCategory::Edit => FileChangeOperation::Updated,
            _ => return Ok(None),
        };
        (operation, locations.as_slice()[0].clone())
    } else if category == ToolCategory::Read
        && update
            .get("title")
            .and_then(Value::as_str)
            .is_some_and(contains_native_path)
    {
        return Ok(Some(SafeText::new("toolLabel", "Read file")?));
    } else {
        return Ok(None);
    };
    Ok(Some(SafeText::new(
        "toolLabel",
        operation.describe(&location),
    )?))
}

fn read_location_label(
    location: &SafeResourceLocation,
    update: &Map<String, Value>,
) -> Option<String> {
    let resource = match location {
        SafeResourceLocation::Resource { resource } => Some(resource),
        SafeResourceLocation::Unavailable {
            display_resource, ..
        } => display_resource.as_ref(),
    };
    if let Some(display) = resource
        .map(|resource| resource.relative_path.as_str())
        .filter(|path| path.len() <= 480 && !path.chars().any(char::is_control))
    {
        return Some(format!("Read {display}"));
    }
    update
        .get("title")
        .and_then(Value::as_str)
        .is_some_and(contains_native_path)
        .then(|| "Read file".to_owned())
}

fn contains_native_path(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("file://") || text.contains(r"\\") {
        return true;
    }
    let bytes = text.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i].is_ascii_alphabetic()
            && bytes.get(i + 1) == Some(&b':')
            && matches!(bytes.get(i + 2), Some(b'\\' | b'/'))
        {
            return true;
        }
        if bytes[i] == b'/' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
            let rest = &lower[i..];
            if [
                "/users/",
                "/home/",
                "/tmp/",
                "/var/",
                "/etc/",
                "/opt/",
                "/root/",
                "/private/",
                "/mnt/",
                "/srv/",
            ]
            .iter()
            .any(|prefix| rest.starts_with(prefix))
            {
                return true;
            }
        }
    }
    false
}

pub(super) fn is_raw_mcp_title(title: &str) -> bool {
    let trimmed = title.trim();
    let body = trimmed
        .strip_prefix("Run ")
        .or_else(|| trimmed.strip_prefix("run "))
        .unwrap_or(trimmed);
    body.starts_with("mcp_")
}

pub(super) fn mcp_tool_info(
    update: &Map<String, Value>,
    explicit_mcp: bool,
) -> Option<McpToolInfo> {
    if let Some(info) = super::tool_classify::call_mcp_tool_info(update) {
        return Some(info);
    }
    let summary = update
        .get("rawInput")
        .and_then(Value::as_object)
        .and_then(|input| input.get("toolSummary"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty());

    for candidate in tool_name_candidates(update) {
        if let Some((raw_server, raw_tool)) = parse_mcp_tool_name(candidate) {
            let server = normalized_label_text::<128>("mcpServer", raw_server).ok()?;
            let tool_label = summary
                .and_then(|text| normalized_label_text::<512>("toolLabel", text).ok())
                .or_else(|| normalized_label_text::<512>("toolLabel", raw_tool).ok())?;
            return Some(McpToolInfo { server, tool_label });
        }
    }

    let title_mcp_tool = super::tool_classify::mcp_title_tool_name(update);
    if !explicit_mcp && title_mcp_tool.is_none() {
        return None;
    }
    let raw_server = update
        .get("_meta")
        .and_then(Value::as_object)
        .and_then(|meta| meta.get("mcpServer"))
        .and_then(Value::as_str)
        .or_else(|| {
            update
                .get("rawInput")
                .and_then(Value::as_object)
                .and_then(|input| {
                    input
                        .get("ServerName")
                        .or_else(|| input.get("server_name"))
                        .or_else(|| input.get("server"))
                })
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|text| !text.is_empty())?;
    let server = normalized_label_text::<128>("mcpServer", raw_server).ok()?;
    let raw_label = summary
        .or(title_mcp_tool)
        .or_else(|| {
            update
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|title| !title.is_empty() && !is_raw_mcp_title(title))
        })
        .unwrap_or("MCP tool");
    let tool_label = normalized_label_text::<512>("toolLabel", raw_label).ok()?;
    Some(McpToolInfo { server, tool_label })
}

impl StandardAcpTranslator {
    pub(super) fn try_step_plan_call(
        &mut self,
        id: &ExternalId,
        update: &Map<String, Value>,
    ) -> Result<Option<Vec<AdapterEvent>>, TranslationError> {
        let Some(payload) = step_checklist_plan(update)? else {
            return Ok(None);
        };
        if self.structural.plan_tools.len() >= MAX_TRACKED_TOOLS {
            return Err(TranslationError::ToolLimit);
        }
        let external_key = self.external_key(update, "plan")?;
        self.admit_open_item(external_key.as_str())?;
        self.structural.plan_tools.insert(id.as_str().to_owned());
        if self.structural.last_plan.as_ref() == Some(&payload) {
            return Ok(Some(vec![AdapterEvent::Absorbed]));
        }
        self.structural.last_plan = Some(payload.clone());
        Ok(Some(vec![AdapterEvent::Item {
            external_key,
            lifecycle: ItemLifecycle::Streaming,
            tool_state: None,
            payload,
        }]))
    }

    pub(super) fn try_step_plan_update(
        &mut self,
        id: &ExternalId,
        update: &Map<String, Value>,
    ) -> Result<Option<Vec<AdapterEvent>>, TranslationError> {
        if !self.structural.plan_tools.contains(id.as_str()) {
            return Ok(None);
        }
        if let Some(payload) = step_checklist_plan(update)? {
            if self.structural.last_plan.as_ref() == Some(&payload) {
                return Ok(Some(vec![AdapterEvent::Absorbed]));
            }
            let external_key = self.external_key(update, "plan")?;
            self.admit_open_item(external_key.as_str())?;
            self.structural.last_plan = Some(payload.clone());
            return Ok(Some(vec![AdapterEvent::Item {
                external_key,
                lifecycle: ItemLifecycle::Streaming,
                tool_state: None,
                payload,
            }]));
        }
        Ok(Some(vec![AdapterEvent::Absorbed]))
    }
}

fn tool_name_candidates(update: &Map<String, Value>) -> impl Iterator<Item = &str> {
    let meta = update.get("_meta").and_then(Value::as_object);
    [
        update.get("name"),
        meta.and_then(|m| m.get("toolName")),
        meta.and_then(|m| m.get("claudeCode"))
            .and_then(|v| v.get("toolName")),
        meta.and_then(|m| m.get("opencode"))
            .and_then(|v| v.get("toolName")),
    ]
    .into_iter()
    .flatten()
    .filter_map(Value::as_str)
}

fn parse_mcp_tool_name(raw: &str) -> Option<(&str, &str)> {
    if let Some(rest) = raw.strip_prefix("mcp__") {
        let (server, tool) = rest.split_once("__")?;
        return (!server.is_empty() && !tool.is_empty()).then_some((server, tool));
    }
    if let Some(rest) = raw.strip_prefix("mcp_") {
        let (server, tool) = rest.split_once('_')?;
        return (!server.is_empty() && !tool.is_empty()).then_some((server, tool));
    }
    None
}

fn step_checklist_plan(
    update: &Map<String, Value>,
) -> Result<Option<NormalizedPayload>, TranslationError> {
    if !matches!(
        update.get("kind").and_then(Value::as_str),
        None | Some("other")
    ) {
        return Ok(None);
    }
    let Some(steps) = update
        .get("rawInput")
        .and_then(Value::as_object)
        .and_then(|input| input.get("steps"))
        .and_then(Value::as_array)
    else {
        return Ok(None);
    };
    if steps.is_empty() {
        if update.get("name").and_then(Value::as_str) != Some("update_steps") {
            return Ok(None);
        }
        return Ok(Some(NormalizedPayload::PlanEntries {
            entries: BoundedVec::new("planEntries", Vec::new())?,
        }));
    }
    let cap = steps.len().min(MAX_PLAN_ENTRIES);
    let mut normalized = Vec::with_capacity(cap);
    for entry in steps.iter().take(cap) {
        let Some(text) = entry
            .get("title")
            .or_else(|| entry.get("content"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
        else {
            return Ok(None);
        };
        let state = match entry
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("pending")
        {
            "pending" => NormalizedPlanState::Pending,
            "in_progress" | "inProgress" => NormalizedPlanState::InProgress,
            "done" | "completed" => NormalizedPlanState::Completed,
            "failed" => NormalizedPlanState::Failed,
            "skipped" | "cancelled" => NormalizedPlanState::Skipped,
            _ => return Ok(None),
        };
        normalized.push(NormalizedPlanEntry {
            label: normalized_label_text::<512>("planEntry", text)?,
            state,
        });
    }
    Ok(Some(NormalizedPayload::PlanEntries {
        entries: BoundedVec::new("planEntries", normalized)?,
    }))
}
