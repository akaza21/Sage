use serde_json::Value;

use sage_acp_core::{MessageFields, sanitized_command_output, sanitized_content_output};
use sage_acp_protocol::{
    command_output::{join_command_output_blocks, retain_command_output},
    contract::{BoundedVec, SafeText},
    intent::{SafeResourceLocation, ToolCategory, UnavailableResourceReason},
};
use sage_core::limits::{COMMAND_RESOURCE_LIMIT, LIMITS};
use sage_core::text::clip_utf8;

use super::decode::{Locations, string};
use super::tool_classify::raw_input_path;
use super::tool_execution::text_bytes;
use super::tool_input::extract_raw_output_text;
use super::{Fields, ResourceMapper, StandardAcpTranslator, TranslationError};

#[derive(Debug, Clone, Default)]
pub(super) struct CommandSnapshot {
    pub(super) output: Option<SafeText<65536>>,
    pub(super) locations: Locations,
}

impl CommandSnapshot {
    fn bytes(&self) -> usize {
        let locations = self.locations.as_slice().iter().map(|location| {
            64 + match location {
                SafeResourceLocation::Resource { resource } => {
                    resource.root_id.as_str().len() + resource.relative_path.as_str().len()
                }
                SafeResourceLocation::Unavailable { label, .. } => label.as_str().len(),
            }
        });
        text_bytes(self.output.as_ref()) + locations.sum::<usize>()
    }
}

impl StandardAcpTranslator {
    pub(super) fn admit_snapshot(&self, id: &str, snapshot: CommandSnapshot) -> CommandSnapshot {
        let others = self.bytes_of_others(id, |record| record.snapshot.bytes());
        if others + snapshot.bytes() <= LIMITS.wire.item_bytes_per_turn as usize {
            snapshot
        } else {
            CommandSnapshot::default()
        }
    }
}

pub(super) fn map_location(path: &str, resources: &impl ResourceMapper) -> SafeResourceLocation {
    match resources.map_existing(path) {
        Ok(resource) => SafeResourceLocation::Resource { resource },
        Err(UnavailableResourceReason::Missing) => match resources.map_missing_display(path) {
            Some(display) => SafeResourceLocation::unavailable_with_display(
                UnavailableResourceReason::Missing,
                display,
            ),
            None => SafeResourceLocation::unavailable(UnavailableResourceReason::Missing),
        },
        Err(reason) => SafeResourceLocation::unavailable(reason),
    }
}

fn located(locations: Vec<SafeResourceLocation>) -> Result<Locations, TranslationError> {
    Ok(BoundedVec::new("toolLocations", locations)?)
}

pub(super) fn path_locations(
    category: ToolCategory,
    update: &Fields,
    resources: &impl ResourceMapper,
) -> Result<Option<Locations>, TranslationError> {
    let names_a_file = matches!(
        category,
        ToolCategory::Read
            | ToolCategory::List
            | ToolCategory::Edit
            | ToolCategory::Create
            | ToolCategory::Delete
            | ToolCategory::Move
            | ToolCategory::Search
            | ToolCategory::ImageView
    );
    if !names_a_file && category != ToolCategory::Execute {
        return Ok(None);
    }
    let from_input = || {
        let path = raw_input_path(update).filter(|_| names_a_file)?;
        Some(located(vec![map_location(path, resources)]))
    };
    match update.get("locations") {
        None => from_input().transpose(),
        Some(Value::Null) => Ok(Some(Default::default())),
        Some(Value::Array(stated)) if stated.is_empty() => from_input()
            .unwrap_or_else(|| Ok(Default::default()))
            .map(Some),
        Some(Value::Array(stated)) => {
            let mapped = stated
                .iter()
                .take(COMMAND_RESOURCE_LIMIT)
                .map(|location| Ok(map_location(string(location, "path")?, resources)));
            located(mapped.collect::<Result<_, TranslationError>>()?).map(Some)
        }
        Some(_) => Err(TranslationError::MalformedFrame),
    }
}

pub(super) fn unwrap_command_envelope(raw: &str) -> (Option<i32>, &str) {
    let trimmed = raw.trim_start();
    if !trimmed.starts_with("Created At:") && !trimmed.starts_with("Command exited with code ") {
        return (None, raw);
    }
    let mut exit_code = None;
    let mut rest = trimmed;
    while let Some((line, next)) = rest.split_once('\n') {
        let line = line.trim();
        if line == "Command output:" {
            return (exit_code, next);
        }
        if let Some(code) = line.strip_prefix("Command exited with code ") {
            exit_code = code.trim_end_matches('.').parse().ok().or(exit_code);
        } else if !line.is_empty()
            && !line.starts_with("Created At:")
            && !line.starts_with("Completed At:")
        {
            break;
        }
        rest = next;
    }
    match exit_code {
        Some(_) => (exit_code, rest),
        None => (None, raw),
    }
}

pub(super) fn stated_output(
    category: ToolCategory,
    update: &Fields,
) -> Result<Option<Option<SafeText<65536>>>, TranslationError> {
    let execute = category == ToolCategory::Execute;
    let retain = |text: &str| {
        let sanitized = if execute {
            sanitized_command_output(unwrap_command_envelope(text).1)?
        } else {
            sanitized_content_output(text)?
        };
        let shown = retain_command_output(&sanitized)
            .and_then(|retained| retained.display_text())
            .ok_or(TranslationError::MalformedFrame)?;
        Ok::<_, TranslationError>(SafeText::new("toolOutput", shown)?)
    };
    if execute && let Some(output) = update.text("rawOutput") {
        return Ok(Some(Some(retain(unwrap_command_envelope(output).1)?)));
    }
    let blocks = match update.get("content") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::Array(content)) => {
            let texts = || {
                content.iter().filter_map(content_block_text).map(|text| {
                    let fenced = text
                        .strip_prefix("```console\n")
                        .and_then(|body| body.strip_suffix("\n```"));
                    fenced.filter(|_| execute).unwrap_or(text)
                })
            };
            let joined = join_command_output_blocks(texts())
                .unwrap_or_else(|| join_bounded_blocks(texts(), LIMITS.wire.frame_bytes as usize));
            let shown = texts().next().is_some() && (execute || !joined.is_empty());
            Some(shown.then(|| retain(&joined)).transpose()?)
        }
        Some(_) => return Err(TranslationError::MalformedFrame),
    };
    match update.get("rawOutput").and_then(extract_raw_output_text) {
        Some(raw) if !matches!(blocks, Some(Some(_))) => Ok(Some(Some(retain(&raw)?))),
        _ => Ok(blocks),
    }
}

pub(super) fn content_block_text(entry: &Value) -> Option<&str> {
    if entry.text("type") == Some("text")
        && let Some(text) = entry.text("text")
    {
        return Some(text);
    }
    let content = entry
        .get("content")
        .filter(|_| entry.text("type") == Some("content"))?;
    content
        .text("text")
        .filter(|_| content.text("type") == Some("text"))
}

pub(super) fn join_bounded_blocks<'a>(
    blocks: impl Iterator<Item = &'a str>,
    max_bytes: usize,
) -> String {
    let mut joined = String::new();
    for block in blocks {
        if !joined.is_empty() {
            if joined.len() >= max_bytes {
                break;
            }
            joined.push('\n');
        }
        let remaining = max_bytes.saturating_sub(joined.len());
        if remaining == 0 {
            break;
        }
        if block.len() <= remaining {
            joined.push_str(block);
        } else {
            joined.push_str(clip_utf8(block, remaining));
            break;
        }
    }
    joined
}
