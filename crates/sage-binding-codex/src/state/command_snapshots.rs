use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::{
    incoming::{
        ResourceMapper,
        support::{command_cwd, command_exit_code, sanitized_command_line_with_roots},
    },
    state::command_output_stream::CommandOutputStream,
};
use sage_acp_protocol::{
    contract::BoundedVec,
    declared_test::{CommandActivity, DeclaredTestCommands},
    intent::SafeResourceLocation,
};
use sage_core::limits::COMMAND_RESOURCE_LIMIT;
use sage_core::limits::LIMITS;

use super::{
    super::incoming::IngressError,
    CodexAdapter,
    command_explore::{CommandExplore, classify, unwrapped_command},
};

type CommandLocations = BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommandStatus {
    InProgress,
    Completed,
    Failed,
    Declined,
    Cancelled,
}

impl CommandStatus {
    pub(crate) fn is_terminal(self) -> bool {
        !matches!(self, Self::InProgress)
    }

    pub(crate) fn to_tool_state(self) -> sage_acp_protocol::lifecycle::ToolState {
        use sage_acp_protocol::lifecycle::ToolState;
        match self {
            Self::InProgress => ToolState::InProgress,
            Self::Completed => ToolState::Completed,
            Self::Failed => ToolState::Failed,
            Self::Declined => ToolState::Declined,
            Self::Cancelled => ToolState::Cancelled,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
struct CommandSnapshot {
    stream: CommandOutputStream,
    command: Option<String>,
    display_command: Option<String>,
    location: Option<SafeResourceLocation>,
    cwd: Option<SafeResourceLocation>,
    exit_code: Option<i32>,
    activity: CommandActivity,
    explore: Option<CommandExplore>,
    process_id: Option<String>,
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

    fn locations(&self) -> Result<CommandLocations, IngressError> {
        BoundedVec::new("commandLocations", self.location.iter().cloned().collect())
            .map_err(|_| IngressError::CollectionLimit)
    }

    fn output(&self) -> Result<Option<String>, IngressError> {
        let display = self.stream.render().map_err(|_| IngressError::Content)?;
        Ok((!display.is_empty()).then_some(display))
    }
}

pub(crate) struct MaterializedCommandItem {
    next: CommandSnapshot,
    pub status: CommandStatus,
    pub command: Option<String>,
    pub display_command: Option<String>,
    pub output: Option<String>,
    pub locations: CommandLocations,
    pub cwd: Option<SafeResourceLocation>,
    pub exit_code: Option<i32>,
    pub activity: CommandActivity,
    pub explore: Option<CommandExplore>,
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

    pub(super) fn materialize<M: ResourceMapper + ?Sized>(
        &self,
        item_id: &str,
        item: &Map<String, Value>,
        mapper: &M,
        declarations: &DeclaredTestCommands,
        terminal: bool,
    ) -> Result<MaterializedCommandItem, IngressError> {
        let status = parse_status(item, terminal);
        let mut next = self.values.get(item_id).cloned().unwrap_or_default();
        let roots = mapper.lexical_roots();
        let raw_cmd = raw_command(item);
        if let Some(command) = raw_cmd {
            next.activity = declarations.activity_for(command);
            next.command = Some(sanitized_command_line_with_roots(command, &roots)?)
                .filter(|value| !value.is_empty());
        } else if matches!(item.get("command"), Some(Value::Null)) {
            next.command = None;
        }

        if let Some(output) = item.get("aggregatedOutput") {
            match output {
                Value::String(value) => {
                    if terminal || status.is_terminal() {
                        next.stream
                            .replace_complete(value)
                            .map_err(|_| IngressError::Content)?;
                    } else {
                        next.stream
                            .replace_unfinished(value)
                            .map_err(|_| IngressError::Content)?;
                    }
                }
                Value::Null => next.stream.clear(),
                _ => crate::incoming::record_unprojected("commandExecution.aggregatedOutput"),
            }
        }
        if terminal || status.is_terminal() {
            next.stream.finish().map_err(|_| IngressError::Content)?;
        }
        if let Some(actions) = item.get("commandActions") {
            next.location = parse_location(actions, mapper);
            next.explore = classify(actions);
            next.display_command = unwrapped_command(actions)
                .and_then(|cmd| sanitized_command_line_with_roots(cmd, &roots).ok())
                .filter(|cmd| !cmd.is_empty());
        } else if item.contains_key("commandActions") {
            next.location = None;
            next.explore = None;
            next.display_command = None;
        }
        if item.contains_key("cwd") {
            next.cwd = command_cwd(item, mapper);
        }
        if item.contains_key("exitCode") {
            next.exit_code = command_exit_code(item);
        }
        if let Some(pid) = item.get("processId").and_then(Value::as_str)
            && !pid.is_empty()
        {
            next.process_id = Some(pid.to_owned());
        }
        let output = next.output()?;
        let locations = next.locations()?;
        let activity = next.activity;
        let command = next.command.clone();
        let display_command = next.display_command.clone();
        let cwd = next.cwd.clone();
        let exit_code = next.exit_code;
        let explore = next.explore.clone();
        Ok(MaterializedCommandItem {
            next,
            status,
            command,
            display_command,
            output,
            locations,
            cwd,
            exit_code,
            activity,
            explore,
        })
    }

    pub(super) fn append_delta(
        &self,
        item_id: &str,
        delta: &str,
    ) -> Result<MaterializedCommandItem, IngressError> {
        let mut next = self
            .values
            .get(item_id)
            .cloned()
            .ok_or(IngressError::Identity)?;
        next.stream
            .append(delta)
            .map_err(|_| IngressError::Content)?;
        let output = next.output()?;
        let locations = next.locations()?;
        let command = next.command.clone();
        let display_command = next.display_command.clone();
        let cwd = next.cwd.clone();
        let exit_code = next.exit_code;
        Ok(MaterializedCommandItem {
            activity: next.activity,
            explore: next.explore.clone(),
            next,
            status: CommandStatus::InProgress,
            command,
            display_command,
            output,
            locations,
            cwd,
            exit_code,
        })
    }

    pub(super) fn commit(
        &mut self,
        item_id: &str,
        materialized: MaterializedCommandItem,
    ) -> Result<(), IngressError> {
        let previous_bytes = self
            .values
            .get(item_id)
            .map_or(0, CommandSnapshot::retained_bytes);
        let next_bytes = materialized.next.retained_bytes();
        let total = self
            .bytes
            .checked_sub(previous_bytes)
            .and_then(|value| value.checked_add(next_bytes))
            .ok_or(IngressError::CollectionLimit)?;
        if total > LIMITS.wire.item_bytes_per_turn as usize
            || (!self.values.contains_key(item_id)
                && self.values.len() >= LIMITS.wire.items_per_turn as usize)
        {
            return Err(IngressError::CollectionLimit);
        }
        self.values.insert(item_id.to_owned(), materialized.next);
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
    pub(crate) fn materialize_command_item<M: ResourceMapper + ?Sized>(
        &self,
        turn: &str,
        item_id: &str,
        item: &Map<String, Value>,
        mapper: &M,
        declarations: &DeclaredTestCommands,
        terminal: bool,
    ) -> Result<MaterializedCommandItem, IngressError> {
        if !self
            .active_turn_id
            .as_ref()
            .is_some_and(|active| active.as_str() == turn)
        {
            return Err(IngressError::Identity);
        }
        self.command_item_snapshots
            .materialize(item_id, item, mapper, declarations, terminal)
    }

    pub(crate) fn commit_command_item(
        &mut self,
        turn: &str,
        item_id: &str,
        materialized: MaterializedCommandItem,
    ) -> Result<(), IngressError> {
        if !self
            .active_turn_id
            .as_ref()
            .is_some_and(|active| active.as_str() == turn)
        {
            return Err(IngressError::Identity);
        }
        self.command_item_snapshots.commit(item_id, materialized)
    }

    pub(crate) fn append_command_output_delta(
        &self,
        turn: &str,
        item_id: &str,
        delta: &str,
    ) -> Result<MaterializedCommandItem, IngressError> {
        if !self
            .active_turn_id
            .as_ref()
            .is_some_and(|active| active.as_str() == turn)
        {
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

fn raw_command(item: &Map<String, Value>) -> Option<&str> {
    item.get("command")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty() && !value.contains('\0'))
}

fn parse_status(item: &Map<String, Value>, terminal: bool) -> CommandStatus {
    let Some(raw) = item.get("status").and_then(Value::as_str) else {
        return CommandStatus::InProgress;
    };
    match raw {
        "inProgress" => CommandStatus::InProgress,
        "completed" => CommandStatus::Completed,
        "failed" => CommandStatus::Failed,
        "declined" => CommandStatus::Declined,
        "cancelled" | "canceled" => CommandStatus::Cancelled,
        _ => {
            crate::incoming::record_unprojected("commandExecution.status");
            if terminal {
                CommandStatus::Failed
            } else {
                CommandStatus::InProgress
            }
        }
    }
}

fn parse_location<M: ResourceMapper + ?Sized>(
    value: &Value,
    mapper: &M,
) -> Option<SafeResourceLocation> {
    let actions = value.as_array()?;
    let [action] = actions.as_slice() else {
        return None;
    };
    let action = action.as_object()?;
    let action_type = action.get("type")?.as_str()?;
    let path = action.get("path")?.as_str()?;
    if action_type != "read"
        || !valid_required_text(action.get("command"))
        || !valid_required_text(action.get("name"))
        || !valid_path(path)
    {
        return None;
    }
    Some(match mapper.map_existing(path) {
        Ok(resource) => SafeResourceLocation::Resource { resource },
        Err(reason) => SafeResourceLocation::unavailable(reason),
    })
}

fn valid_required_text(value: Option<&Value>) -> bool {
    value.and_then(Value::as_str).is_some_and(|value| {
        !value.is_empty()
            && value.len() <= LIMITS.wire.frame_bytes as usize
            && !value.contains('\0')
    })
}

fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= LIMITS.wire.absolute_path_bytes_native_only as usize
        && !path.contains('\0')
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
