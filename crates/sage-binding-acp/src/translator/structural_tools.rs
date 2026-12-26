use serde_json::Value;

use sage_acp_core::{MessageFields, normalized_label_text};
use sage_acp_protocol::{
    contract::SafeText,
    intent::{
        ExternalId, FileChangeOperation, MAX_PLAN_ENTRIES, NormalizedPayload, NormalizedPlanEntry,
        NormalizedPlanState, SafeResourceLocation, ToolCategory,
    },
    lifecycle::ItemLifecycle,
};

use super::decode::{Locations, filled, first_field, plan_entries, plan_state};
use super::diff_content::ToolFrame;
use super::diff_records::DiffObservation;
use super::tool_mcp::tool_name_candidates;
use super::{
    AdapterEvent, Fields, MAX_TRACKED_TOOLS, ResourceMapper, StandardAcpTranslator, Translated,
    TranslationError,
};

pub(super) fn verified_write_file(update: &Fields, resources: &impl ResourceMapper) -> bool {
    let only = |key| match update.list(key)?.as_slice() {
        [entry] => Some(entry),
        _ => None,
    };
    let is_known = |entry: &Value| {
        let path = entry.text("path");
        path.is_some_and(|path| resources.map_existing(path).is_ok())
    };
    update.text("kind") == Some("write")
        && (only("locations").is_some_and(is_known)
            || only("content")
                .is_some_and(|entry| entry.text("type") == Some("diff") && is_known(entry)))
}

pub(super) fn file_action_label(
    frame: &ToolFrame<'_, impl ResourceMapper>,
    category: ToolCategory,
    locations: &Locations,
    observed: &[(String, DiffObservation)],
) -> Result<Option<SafeText<512>>, TranslationError> {
    if category == ToolCategory::Execute {
        return Ok(None);
    }
    let kind = frame.update.text("kind");
    let label = match (observed, locations.as_slice()) {
        ([(_, seen)], _) => {
            let location = match frame.resources.map_existing(&seen.facts.native_path) {
                Ok(resource) => SafeResourceLocation::Resource { resource },
                Err(reason) => SafeResourceLocation::unavailable(reason),
            };
            Some(seen.facts.operation.describe(&location))
        }
        ([], [location]) if category == ToolCategory::Read => {
            read_location_label(location, frame.update)
        }
        ([], [location]) if kind == Some("write") || category == ToolCategory::Create => {
            Some(FileChangeOperation::Created.describe(location))
        }
        ([], [location]) if kind == Some("edit") && category == ToolCategory::Edit => {
            Some(FileChangeOperation::Updated.describe(location))
        }
        ([], [_]) => None,
        _ if category == ToolCategory::Read => hidden_path_label(frame.update),
        _ => None,
    };
    Ok(label
        .map(|label| SafeText::new("toolLabel", label))
        .transpose()?)
}

fn read_location_label(location: &SafeResourceLocation, update: &Fields) -> Option<String> {
    location
        .named()
        .map(|resource| resource.relative_path.as_str())
        .filter(|path| path.len() <= 480 && !path.chars().any(char::is_control))
        .map(|path| format!("Read {path}"))
        .or_else(|| hidden_path_label(update))
}

fn hidden_path_label(update: &Fields) -> Option<String> {
    let names_path = update.text("title").is_some_and(contains_native_path);
    names_path.then(|| "Read file".to_owned())
}

fn contains_native_path(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("file://") || text.contains(r"\\") {
        return true;
    }
    let bytes = text.as_bytes();
    let drive = bytes.windows(3).any(|window| {
        window[0].is_ascii_alphabetic() && window[1] == b':' && matches!(window[2], b'\\' | b'/')
    });
    drive
        || lower.match_indices('/').any(|(at, _)| {
            (at == 0 || bytes[at - 1].is_ascii_whitespace())
                && [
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
                .any(|prefix| lower[at..].starts_with(prefix))
        })
}

impl StandardAcpTranslator {
    pub(super) fn try_step_plan(
        &mut self,
        id: &ExternalId,
        update: &Fields,
        opening: bool,
    ) -> Result<Option<Vec<AdapterEvent>>, TranslationError> {
        if !opening && !self.turn.plan_tools.contains(id.as_str()) {
            return Ok(None);
        }
        let payload = step_checklist_plan(update)?;
        if opening {
            if payload.is_none() && !is_step_plan_tool(update) {
                return Ok(None);
            }
            if self.turn.plan_tools.len() >= MAX_TRACKED_TOOLS {
                return Err(TranslationError::ToolLimit);
            }
            self.turn.plan_tools.insert(id.as_str().to_owned());
        }
        match payload.filter(|payload| self.turn.last_plan.as_ref() != Some(payload)) {
            Some(payload) => self.show_plan(update, payload).map(Some),
            None => Ok(Some(vec![AdapterEvent::Absorbed])),
        }
    }

    fn show_plan(&mut self, update: &Fields, payload: NormalizedPayload) -> Translated {
        let external_key = self.external_key(update, "plan")?;
        self.admit_item(self.turn.replies.is_open(external_key.as_str()))?;
        self.turn.last_plan = Some(payload.clone());
        Ok(vec![AdapterEvent::item(
            external_key,
            ItemLifecycle::Streaming,
            payload,
        )])
    }
}

fn may_be_plan(update: &Fields) -> bool {
    matches!(update.text("kind"), None | Some("other"))
}

fn is_step_plan_tool(update: &Fields) -> bool {
    may_be_plan(update)
        && tool_name_candidates(update)
            .chain(update.text("title"))
            .any(|name| matches!(name.trim(), "update_steps" | "todowrite"))
}

fn step_checklist_plan(update: &Fields) -> Result<Option<NormalizedPayload>, TranslationError> {
    let stated = update
        .object("rawInput")
        .and_then(|input| first_field(input, &["steps", "todos"]))
        .or_else(|| update.get("rawOutput")?.pointer("/metadata/todos"))
        .and_then(Value::as_array);
    let Some(steps) = stated.filter(|_| may_be_plan(update)) else {
        return Ok(None);
    };
    if steps.is_empty() && !is_step_plan_tool(update) {
        return Ok(None);
    }
    let mut entries = Vec::with_capacity(steps.len().min(MAX_PLAN_ENTRIES));
    for step in steps.iter().take(MAX_PLAN_ENTRIES) {
        let title = step.get("title").or_else(|| step.get("content"));
        let Some(title) = title.and_then(Value::as_str).and_then(filled) else {
            return Ok(None);
        };
        entries.push(NormalizedPlanEntry {
            label: normalized_label_text("planEntry", title)?,
            state: match step.text("status").unwrap_or("pending") {
                "done" => NormalizedPlanState::Completed,
                "canceled" => NormalizedPlanState::Skipped,
                status => plan_state(status).unwrap_or(NormalizedPlanState::Pending),
            },
        });
    }
    plan_entries(entries).map(Some)
}
