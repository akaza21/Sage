use sage_acp_core::MessageFields;
use std::collections::BTreeMap;

use serde_json::{Map, Value};

use sage_acp_protocol::{
    declared_test::{CommandActivity, DeclaredTestCommands},
    intent::SafeResourceLocation,
    lifecycle::ToolState,
};
use sage_core::limits::LIMITS;

use crate::incoming::{
    IngressError, ResourceMapper, parse_tool_state, record_unprojected,
    support::{command_exit_code, mapped_path, sanitized_command_line_with_roots},
};

use super::{
    CodexAdapter,
    command_explore::{CommandExplore, classify, shown_command},
    command_output_stream::CommandOutputStream,
};

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct CommandSnapshot {
    pub stream: CommandOutputStream,
    pub command: Option<String>,
    pub display_command: Option<String>,
    pub location: Option<SafeResourceLocation>,
    pub cwd: Option<SafeResourceLocation>,
    pub exit_code: Option<i32>,
    pub activity: CommandActivity,
    pub explore: Option<CommandExplore>,
    pub process_id: Option<String>,
}

impl CommandSnapshot {
    fn retained_bytes(&self) -> usize {
        self.stream
            .retained_bytes()
            .saturating_add(
                self.explore
                    .as_ref()
                    .map_or(0, CommandExplore::retained_bytes),
            )
            .saturating_add(self.command.as_ref().map_or(0, String::len))
            .saturating_add(self.display_command.as_ref().map_or(0, String::len))
            .saturating_add(location_bytes(self.location.as_ref()))
            .saturating_add(location_bytes(self.cwd.as_ref()))
            .saturating_add(self.process_id.as_ref().map_or(0, String::len))
    }

    fn output(&self) -> Result<Option<String>, IngressError> {
        let display = self.stream.render().map_err(|_| IngressError::Content)?;
        Ok((!display.is_empty()).then_some(display))
    }
}

pub(crate) struct CommandUpdate {
    pub next: CommandSnapshot,
    pub status: ToolState,
    pub output: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct CommandItemSnapshots {
    values: BTreeMap<String, CommandSnapshot>,
    bytes: usize,
}

impl CommandItemSnapshots {
    pub(super) fn clear(&mut self) {
        self.values.clear();
        self.bytes = 0;
    }

    pub(super) fn update<M: ResourceMapper + ?Sized>(
        &self,
        item_id: &str,
        item: &Map<String, Value>,
        mapper: &M,
        declarations: &DeclaredTestCommands,
        terminal: bool,
    ) -> Result<CommandUpdate, IngressError> {
        let status = parse_status(item, terminal);
        let ended = terminal || status != ToolState::InProgress;
        let mut next = self.values.get(item_id).cloned().unwrap_or_default();
        let roots = mapper.lexical_roots();
        if let Some(command) = item
            .text("command")
            .filter(|value| !value.is_empty() && !value.contains('\0'))
        {
            next.activity = declarations.activity_for(command);
            next.command = Some(sanitized_command_line_with_roots(command, &roots)?)
                .filter(|value| !value.is_empty());
        } else if matches!(item.get("command"), Some(Value::Null)) {
            next.command = None;
        }

        if let Some(output) = item.get("aggregatedOutput") {
            match output {
                Value::String(value) => {
                    let replaced = if ended {
                        next.stream.replace_complete(value)
                    } else {
                        next.stream.replace_unfinished(value)
                    };
                    replaced.map_err(|_| IngressError::Content)?;
                }
                Value::Null => next.stream.clear(),
                _ => record_unprojected("commandExecution.aggregatedOutput"),
            }
        }
        if ended {
            next.stream.finish().map_err(|_| IngressError::Content)?;
        }
        if let Some(actions) = item.get("commandActions") {
            next.location = parse_location(actions, mapper);
            next.explore = classify(actions);
        }
        if item.contains_key("command") || item.contains_key("commandActions") {
            next.display_command = shown_command(item, &roots);
        }
        if item.contains_key("cwd") {
            next.cwd = mapped_path(item.text("cwd"), mapper);
        }
        if item.contains_key("exitCode") {
            next.exit_code = command_exit_code(item);
        }
        if let Some(pid) = item.text("processId")
            && !pid.is_empty()
        {
            next.process_id = Some(pid.to_owned());
        }
        Ok(CommandUpdate {
            output: next.output()?,
            status,
            next,
        })
    }

    pub(super) fn append_delta(
        &self,
        item_id: &str,
        delta: &str,
    ) -> Result<CommandUpdate, IngressError> {
        let mut next = self
            .values
            .get(item_id)
            .cloned()
            .ok_or(IngressError::Identity)?;
        next.stream
            .append(delta)
            .map_err(|_| IngressError::Content)?;
        Ok(CommandUpdate {
            output: next.output()?,
            status: ToolState::InProgress,
            next,
        })
    }

    pub(super) fn commit(
        &mut self,
        item_id: &str,
        next: CommandSnapshot,
    ) -> Result<(), IngressError> {
        let known = self.values.get(item_id);
        let total = self
            .bytes
            .checked_sub(known.map_or(0, CommandSnapshot::retained_bytes))
            .and_then(|value| value.checked_add(next.retained_bytes()))
            .ok_or(IngressError::CollectionLimit)?;
        if total > LIMITS.wire.item_bytes_per_turn as usize
            || (known.is_none() && self.values.len() >= LIMITS.wire.items_per_turn as usize)
        {
            return Err(IngressError::CollectionLimit);
        }
        self.values.insert(item_id.to_owned(), next);
        self.bytes = total;
        Ok(())
    }

    pub(super) fn remove(&mut self, item_id: &str) {
        if let Some(snapshot) = self.values.remove(item_id) {
            self.bytes = self.bytes.saturating_sub(snapshot.retained_bytes());
        }
    }
}

impl CodexAdapter {
    pub(crate) fn update_command_item<M: ResourceMapper + ?Sized>(
        &self,
        turn: &str,
        item_id: &str,
        item: &Map<String, Value>,
        mapper: &M,
        declarations: &DeclaredTestCommands,
        terminal: bool,
    ) -> Result<CommandUpdate, IngressError> {
        if !self.is_active_turn(turn) {
            return Err(IngressError::Identity);
        }
        self.command_item_snapshots
            .update(item_id, item, mapper, declarations, terminal)
    }

    pub(crate) fn commit_command_item(
        &mut self,
        turn: &str,
        item_id: &str,
        next: CommandSnapshot,
    ) -> Result<(), IngressError> {
        if !self.is_active_turn(turn) {
            return Err(IngressError::Identity);
        }
        self.command_item_snapshots.commit(item_id, next)
    }

    pub(crate) fn append_command_output_delta(
        &self,
        turn: &str,
        item_id: &str,
        delta: &str,
    ) -> Result<CommandUpdate, IngressError> {
        if !self.is_active_turn(turn) {
            return Err(IngressError::Identity);
        }
        self.command_item_snapshots.append_delta(item_id, delta)
    }

    pub(crate) fn remove_command_item(&mut self, item_id: &str) {
        self.command_item_snapshots.remove(item_id);
    }

    pub(crate) fn shown_command(&self, item_id: &str) -> Option<String> {
        let snapshot = self.command_item_snapshots.values.get(item_id)?;
        snapshot
            .display_command
            .clone()
            .or_else(|| snapshot.command.clone())
    }

    pub(crate) fn clear_command_items(&mut self) {
        self.command_item_snapshots.clear();
    }

    /// True when `process_id` belongs to a still-running foreground `commandExecution` item (`BB7`).
    pub(crate) fn is_active_foreground_process(&self, process_id: &str) -> bool {
        self.command_item_snapshots
            .values
            .values()
            .any(|snap| snap.process_id.as_deref() == Some(process_id))
    }
}

fn parse_status(item: &Map<String, Value>, terminal: bool) -> ToolState {
    let Some(raw) = item.text("status") else {
        return ToolState::InProgress;
    };
    parse_tool_state(raw).unwrap_or_else(|| {
        record_unprojected("commandExecution.status");
        if terminal {
            ToolState::Failed
        } else {
            ToolState::InProgress
        }
    })
}

fn parse_location<M: ResourceMapper + ?Sized>(
    value: &Value,
    mapper: &M,
) -> Option<SafeResourceLocation> {
    let [action] = value.as_array()?.as_slice() else {
        return None;
    };
    let complete = action.text("type")? == "read"
        && valid_required_text(action.text("command"))
        && valid_required_text(action.text("name"));
    mapped_path(action.text("path").filter(|_| complete), mapper)
}

fn valid_required_text(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        !value.is_empty()
            && value.len() <= LIMITS.wire.frame_bytes as usize
            && !value.contains('\0')
    })
}

fn location_bytes(location: Option<&SafeResourceLocation>) -> usize {
    match location {
        Some(SafeResourceLocation::Resource { resource }) => resource
            .root_id
            .as_str()
            .len()
            .saturating_add(resource.relative_path.as_str().len()),
        Some(SafeResourceLocation::Unavailable { label, .. }) => label.as_str().len(),
        None => 0,
    }
}
