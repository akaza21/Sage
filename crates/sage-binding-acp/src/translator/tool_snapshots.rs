use serde_json::{Map, Value};

use sage_acp_protocol::{
    command_output::{join_command_output_blocks, retain_command_output},
    contract::{BoundedVec, SafeText},
    intent::{SafeResourceLocation, ToolCategory, UnavailableResourceReason},
};
use sage_core::limits::COMMAND_RESOURCE_LIMIT;
use sage_core::limits::LIMITS;

use super::super::surface::ToolCallContentKind;
use super::{ResourceMapper, StandardAcpTranslator, TranslationError};
use sage_acp_core::{sanitized_command_output, sanitized_content_output};

type CommandSnapshot = (
    Option<SafeText<65536>>,
    BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>,
);

impl StandardAcpTranslator {
    pub(super) fn command_snapshot(&self, id: &str) -> CommandSnapshot {
        self.command_snapshots
            .get(id)
            .cloned()
            .unwrap_or((None, Default::default()))
    }

    pub(super) fn validate_command_snapshot(
        &self,
        id: &str,
        next: &CommandSnapshot,
    ) -> Result<(), TranslationError> {
        let old = self
            .command_snapshots
            .get(id)
            .map(command_snapshot_bytes)
            .unwrap_or(0);
        let total = self
            .command_snapshot_bytes
            .checked_sub(old)
            .and_then(|value| value.checked_add(command_snapshot_bytes(next)))
            .ok_or(TranslationError::ItemLimit)?;
        (total <= LIMITS.wire.item_bytes_per_turn as usize)
            .then_some(())
            .ok_or(TranslationError::ItemLimit)
    }

    pub(super) fn admit_snapshot(
        &self,
        id: &str,
        snapshot: CommandSnapshot,
        _command: bool,
    ) -> Result<CommandSnapshot, TranslationError> {
        match self.validate_command_snapshot(id, &snapshot) {
            Ok(()) => Ok(snapshot),
            Err(_) => Ok((None, Default::default())),
        }
    }

    pub(super) fn store_command_snapshot(&mut self, id: &str, next: CommandSnapshot) {
        let old = self
            .command_snapshots
            .get(id)
            .map(command_snapshot_bytes)
            .unwrap_or(0);
        self.command_snapshot_bytes = self
            .command_snapshot_bytes
            .saturating_sub(old)
            .saturating_add(command_snapshot_bytes(&next));
        if next.0.is_none() && next.1.as_slice().is_empty() {
            self.command_snapshots.remove(id);
        } else {
            self.command_snapshots.insert(id.to_owned(), next);
        }
    }
}

fn command_snapshot_bytes((output, locations): &CommandSnapshot) -> usize {
    output.as_ref().map_or(0, |value| value.as_str().len())
        + locations
            .as_slice()
            .iter()
            .map(|location| match location {
                SafeResourceLocation::Resource { resource } => {
                    resource.root_id.as_str().len() + resource.relative_path.as_str().len() + 64
                }
                SafeResourceLocation::Unavailable { label, .. } => label.as_str().len() + 64,
            })
            .sum::<usize>()
}

#[derive(Debug, Clone)]
pub(super) struct CommandPatch {
    output: Option<Option<SafeText<65536>>>,
    locations: Option<BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>>,
}

impl CommandPatch {
    pub(super) fn locations_only(
        locations: Option<BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>>,
    ) -> Self {
        Self {
            output: None,
            locations,
        }
    }

    pub(super) fn retains_output(&self, (output, _): &CommandSnapshot) -> bool {
        match self.output.as_ref() {
            None => true,
            Some(next) => {
                next.as_ref().map(SafeText::as_str) == output.as_ref().map(SafeText::as_str)
            }
        }
    }

    pub(super) fn apply(self, (output, locations): CommandSnapshot) -> CommandSnapshot {
        (
            self.output.unwrap_or(output),
            self.locations.unwrap_or(locations),
        )
    }
}

fn map_location(path: &str, resources: &impl ResourceMapper) -> SafeResourceLocation {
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

fn fallback_input_location(
    category: ToolCategory,
    update: &Map<String, Value>,
    resources: &impl ResourceMapper,
) -> Result<Option<BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>>, TranslationError> {
    if matches!(
        category,
        ToolCategory::Read
            | ToolCategory::Edit
            | ToolCategory::Delete
            | ToolCategory::Move
            | ToolCategory::Search
            | ToolCategory::ImageView
    ) && let Some(path) = super::tool_classify::raw_input_path(update)
    {
        return Ok(Some(BoundedVec::<
            SafeResourceLocation,
            { COMMAND_RESOURCE_LIMIT },
        >::new(
            "toolLocations",
            vec![map_location(path, resources)],
        )?));
    }
    Ok(None)
}

pub(super) fn path_locations(
    category: ToolCategory,
    update: &Map<String, Value>,
    resources: &impl ResourceMapper,
) -> Result<Option<BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>>, TranslationError> {
    if !matches!(
        category,
        ToolCategory::Read
            | ToolCategory::Edit
            | ToolCategory::Delete
            | ToolCategory::Move
            | ToolCategory::Search
            | ToolCategory::Execute
            | ToolCategory::ImageView
    ) {
        return Ok(None);
    }
    match update.get("locations") {
        None => fallback_input_location(category, update, resources),
        Some(Value::Null) => Ok(Some(Default::default())),
        Some(Value::Array(locations)) if locations.is_empty() => {
            if let Some(fallback) = fallback_input_location(category, update, resources)? {
                return Ok(Some(fallback));
            }
            Ok(Some(Default::default()))
        }
        Some(Value::Array(locations)) => {
            let cap = locations.len().min(COMMAND_RESOURCE_LIMIT);
            let mut mapped = Vec::with_capacity(cap);
            for location in locations.iter().take(cap) {
                let path = location
                    .get("path")
                    .and_then(Value::as_str)
                    .ok_or(TranslationError::MalformedFrame)?;
                mapped.push(map_location(path, resources));
            }
            Ok(Some(BoundedVec::<
                SafeResourceLocation,
                { COMMAND_RESOURCE_LIMIT },
            >::new("toolLocations", mapped)?))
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
    while let Some(newline) = rest.find('\n') {
        let line = rest[..newline].trim();
        let next = &rest[newline + 1..];
        if line.starts_with("Created At:") || line.starts_with("Completed At:") {
            rest = next;
            continue;
        }
        if let Some(code_part) = line.strip_prefix("Command exited with code ") {
            let digits = code_part.trim_end_matches('.');
            if let Ok(code) = digits.parse::<i32>() {
                exit_code = Some(code);
            }
            rest = next;
            continue;
        }
        if line == "Command output:" {
            return (exit_code, next);
        }
        if line.is_empty() {
            rest = next;
            continue;
        }
        break;
    }
    if exit_code.is_some() {
        (exit_code, rest)
    } else {
        (None, raw)
    }
}

pub(super) fn command_update_payload(
    update: &Map<String, Value>,
    locations: Option<BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>>,
) -> Result<CommandPatch, TranslationError> {
    if let Some(output) = update.get("rawOutput").and_then(Value::as_str) {
        let (_, unwrapped) = unwrap_command_envelope(output);
        return Ok(CommandPatch {
            output: Some(Some(retained_output(unwrapped)?)),
            locations,
        });
    }
    let patch = output_patch(update, locations, command_block_text, retained_output, true)?;
    if patch.output.as_ref().is_some_and(Option::is_some) {
        return Ok(patch);
    }
    if let Some(raw) = update
        .get("rawOutput")
        .and_then(super::tool_input::extract_raw_output_text)
    {
        return Ok(CommandPatch {
            output: Some(Some(retained_output(&raw)?)),
            locations: patch.locations,
        });
    }
    Ok(patch)
}

pub(super) fn content_update_payload(
    update: &Map<String, Value>,
    locations: Option<BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>>,
) -> Result<CommandPatch, TranslationError> {
    let patch = output_patch(
        update,
        locations,
        content_block_text,
        retained_content,
        false,
    )?;
    if patch.output.as_ref().is_some_and(Option::is_some) {
        return Ok(patch);
    }
    if let Some(raw) = update
        .get("rawOutput")
        .and_then(super::tool_input::extract_raw_output_text)
    {
        return Ok(CommandPatch {
            output: Some(Some(retained_content(&raw)?)),
            locations: patch.locations,
        });
    }
    Ok(patch)
}

fn command_block_text(entry: &Value) -> Option<&str> {
    content_block_text(entry).map(|text| {
        text.strip_prefix("```console\n")
            .and_then(|body| body.strip_suffix("\n```"))
            .unwrap_or(text)
    })
}

pub(super) fn content_block_text(entry: &Value) -> Option<&str> {
    if entry.get("type").and_then(Value::as_str) == Some("text")
        && let Some(text) = entry.get("text").and_then(Value::as_str)
    {
        return Some(text);
    }
    let content = (entry.get("type").and_then(Value::as_str)
        == Some(ToolCallContentKind::Content.as_wire()))
    .then(|| entry.get("content"))
    .flatten()?;
    (content.get("type").and_then(Value::as_str) == Some("text"))
        .then(|| content.get("text").and_then(Value::as_str))
        .flatten()
}

fn output_patch(
    update: &Map<String, Value>,
    locations: Option<BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>>,
    text_of: fn(&Value) -> Option<&str>,
    retain: fn(&str) -> Result<SafeText<65536>, TranslationError>,
    preserve_empty: bool,
) -> Result<CommandPatch, TranslationError> {
    let output = match update.get("content") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::Array(content)) => {
            let mut blocks = content.iter().filter_map(text_of).peekable();
            let emitted = blocks.peek().is_some();
            let joined = join_command_output_blocks(blocks).unwrap_or_else(|| {
                join_bounded_blocks(
                    content.iter().filter_map(text_of),
                    LIMITS.wire.frame_bytes as usize,
                )
            });
            Some(
                (emitted && (preserve_empty || !joined.is_empty()))
                    .then(|| retain(&joined))
                    .transpose()?,
            )
        }
        Some(_) => return Err(TranslationError::MalformedFrame),
    };
    Ok(CommandPatch { output, locations })
}

fn retained_output(output: &str) -> Result<SafeText<65536>, TranslationError> {
    let (_, unwrapped) = unwrap_command_envelope(output);
    retained_sanitized_output(&sanitized_command_output(unwrapped)?)
}

fn retained_content(output: &str) -> Result<SafeText<65536>, TranslationError> {
    retained_sanitized_output(&sanitized_content_output(output)?)
}

fn retained_sanitized_output(sanitized: &str) -> Result<SafeText<65536>, TranslationError> {
    let text = retain_command_output(sanitized)
        .and_then(|retained| retained.display_text())
        .ok_or(TranslationError::MalformedFrame)?;
    SafeText::new("toolOutput", text).map_err(Into::into)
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
            let mut end = remaining;
            while end > 0 && !block.is_char_boundary(end) {
                end -= 1;
            }
            joined.push_str(&block[..end]);
            break;
        }
    }
    joined
}
