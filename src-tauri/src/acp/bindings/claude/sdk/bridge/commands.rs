use serde_json::{Value, json};

use crate::acp::{
    bindings::adapter::AdapterRuntimeError,
    slash_commands::{AvailableCommand, CommandDispatch, CommandSource},
};

/// Parses Claude Code's native `commands` catalog array directly into
/// `AvailableCommand` entries without intermediate ACP JSON.
pub(in crate::acp::bindings::claude::sdk) fn available_commands(
    reply: &Value,
) -> Result<Vec<AvailableCommand>, AdapterRuntimeError> {
    let rows = reply
        .get("commands")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    fn builtin(row: &Value) -> bool {
        row.get("builtin").and_then(Value::as_bool) == Some(true)
    }
    fn name(row: &Value) -> Option<&str> {
        row.get("name").and_then(Value::as_str)
    }
    // Claude Code keeps a retired command in its catalog with a "(removed)"
    // description; a name whose running row is retired is not offered.
    let mut running = std::collections::HashMap::<&str, &Value>::new();
    for row in rows {
        if let Some(this) = name(row) {
            running
                .entry(this)
                .and_modify(|first| {
                    if !builtin(first) && builtin(row) {
                        *first = row;
                    }
                })
                .or_insert(row);
        }
    }
    let retired = |this: &str| {
        running
            .get(this)
            .and_then(|row| row.get("description").and_then(Value::as_str))
            .is_some_and(|description| description.starts_with("(removed)"))
    };

    let mut commands = Vec::with_capacity(rows.len());
    for command in rows {
        let Some(this) = name(command).filter(|this| !retired(this)) else {
            continue;
        };
        let description = command
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let hint = command
            .get("argumentHint")
            .and_then(Value::as_str)
            .filter(|hint| !hint.is_empty());
        let (source, label) = if builtin(command) {
            (CommandSource::Builtin, None)
        } else if let Some((plugin, _)) = this.split_once(':') {
            (CommandSource::Plugin, Some(plugin))
        } else {
            let source = CommandSource::from_wire(Some(
                command
                    .get("source")
                    .and_then(Value::as_str)
                    .unwrap_or("skill"),
            ));
            (source, command.get("sourceLabel").and_then(Value::as_str))
        };
        let mut entry =
            AvailableCommand::new(this, description, hint, source, CommandDispatch::Prompt)?;
        if let Some(aliases) = command.get("aliases").and_then(Value::as_array) {
            entry = entry.with_aliases(aliases.iter().filter_map(Value::as_str));
        }
        entry = entry.with_source_label(label);
        commands.push(entry);
    }
    Ok(commands)
}

/// Read only envelope fields here; both validators still check every catalog row.
#[derive(serde::Deserialize)]
struct CatalogEnvelope {
    r#type: String,
    subtype: Option<String>,
    response: Option<CatalogResponse>,
}

#[derive(serde::Deserialize)]
struct CatalogResponse {
    subtype: String,
    request_id: String,
}

impl super::SdkBridge {
    /// Records native goal capability from `commands` and emits `CommandsUpdated`.
    pub(super) fn catalog_update(&mut self, commands: Vec<AvailableCommand>) -> super::BridgeEvent {
        self.goal_support(&commands);
        super::BridgeEvent::CommandsUpdated(commands)
    }

    pub(in crate::acp::bindings::claude::sdk) fn refreshing_commands(&self) -> bool {
        self.pending
            .values()
            .any(|pending| matches!(pending, super::Pending::Commands))
    }

    /// Claude Code 2.1.322's SDK reinitialize() sends initialize again.
    /// supportedCommands() itself only reads the cached initialize response.
    pub(in crate::acp::bindings::claude::sdk) fn refresh_commands(
        &mut self,
    ) -> Result<Value, super::BridgeError> {
        self.control(
            json!({"subtype":"initialize","perTaskStopAffordance":true,"forwardSubagentText":true}),
            super::Pending::Commands,
        )
    }

    pub(in crate::acp::bindings::claude::sdk) fn command_catalog_path(
        &self,
        bytes: &[u8],
    ) -> crate::acp::transport::CommandWirePath {
        use crate::acp::transport::CommandWirePath::{Commands, Field, Other, Unread};
        let Ok(envelope) = serde_json::from_slice::<CatalogEnvelope>(bytes) else {
            return Other;
        };
        match envelope.r#type.as_str() {
            "system" if envelope.subtype.as_deref() == Some("commands_changed") => {
                Field("commands", &Commands)
            }
            "control_response"
                if envelope.response.as_ref().is_some_and(|response| {
                    response.subtype == "success"
                        && matches!(
                            self.pending.get(&response.request_id),
                            Some(super::Pending::Initialize | super::Pending::Commands)
                        )
                }) =>
            {
                Field(
                    "response",
                    &Field("response", &Field("commands", &Commands)),
                )
            }
            // A reply Sage only waits for: its payload, such as the
            // `get_settings` echo of a large managed policy, is never read.
            "control_response"
                if envelope.response.as_ref().is_some_and(|response| {
                    self.pending
                        .get(&response.request_id)
                        .is_some_and(super::Pending::discards_reply)
                }) =>
            {
                Field("response", &Field("response", &Unread))
            }
            _ => Other,
        }
    }
}
