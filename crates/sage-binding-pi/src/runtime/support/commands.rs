use serde_json::{Value, json};

use sage_acp_core::{
    AdapterEgress, AdapterEvent, AdapterRuntimeError, AvailableCommand, CommandDispatch,
    CommandPanel, CommandSource, CommandSourceInfo, NativeControl, OrAdapterError, Prompt,
    SessionAction, place_commands, wire_text,
};

use super::super::PiRuntime;
use crate::Request;

const COMPACT: &str = "compact";
const SESSION: &str = "session";

pub(super) fn prompt_fields(prompt: &Prompt) -> Result<Value, AdapterRuntimeError> {
    let images = prompt.images.echoed();
    let images = images.map_err(|_| AdapterRuntimeError::UnsupportedCommand)?;
    let mut fields = json!({"message": prompt.resources.inline(prompt.as_str())});
    if !images.is_empty() {
        fields["images"] = images
            .into_iter()
            .map(|(media_type, data)| json!({"type":"image","data":data,"mimeType":media_type}))
            .collect();
    }
    Ok(fields)
}

fn command(value: &Value) -> Result<AvailableCommand, AdapterRuntimeError> {
    let wire = CommandSource::from_wire(value["source"].as_str());
    let dispatch = match wire {
        CommandSource::Extension => CommandDispatch::CommandTurn,
        _ => CommandDispatch::Prompt,
    };
    let source = if wire == CommandSource::Extension && value["sourceInfo"]["source"] == "builtin" {
        CommandSource::Builtin
    } else {
        wire
    };
    let description = match value.get("description") {
        None => "",
        Some(description) => wire_text(description)?,
    };
    AvailableCommand::new(
        wire_text(&value["name"])?,
        description,
        None,
        source,
        dispatch,
    )
    .map(|command| {
        let mut command = command.with_source_label(source_label(value));
        command.source_info = CommandSourceInfo::from_wire(&value["sourceInfo"]).map(Box::new);
        command
    })
}

fn source_label(value: &Value) -> Option<&str> {
    let info = &value["sourceInfo"];
    fn leaf(path: &str) -> Option<&str> {
        path.trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .filter(|name| !name.is_empty())
    }
    if info["origin"] == "package"
        && let Some(package) = info["baseDir"].as_str().and_then(leaf)
    {
        return Some(package);
    }
    let file = info["path"].as_str().and_then(leaf)?;
    Some(file.rsplit_once('.').map_or(file, |(stem, _)| stem))
}

fn with_builtins(value: &Value) -> Result<Vec<AvailableCommand>, AdapterRuntimeError> {
    let builtins = [
        AvailableCommand::new(
            SESSION,
            "Show session info and stats",
            None,
            CommandSource::Builtin,
            CommandDispatch::Panel(CommandPanel::Status),
        )?,
        AvailableCommand::new(
            COMPACT,
            "Manually compact the session context",
            None,
            CommandSource::Builtin,
            CommandDispatch::Builtin,
        )?,
    ];
    let listed = value.as_array().or_frame()?;
    let commands = builtins
        .into_iter()
        .map(Ok)
        .chain(listed.iter().map(command))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(commands)
}

impl PiRuntime {
    pub(in crate::runtime) fn project_terminal_handoff(&self) {
        self.commands.update_terminal_handoff(
            crate::manifest::terminal_metadata(),
            self.session_file
                .as_ref()
                .map(sage_acp_protocol::contract::RequiredText::as_str),
        );
    }
    pub(super) fn list_commands(
        &mut self,
        value: Value,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        self.commands_pending = false;
        let version = self
            .launch
            .as_ref()
            .and_then(|launch| launch.harness_version())
            .and_then(sage_acp_core::ReleaseVersion::parse);
        let supports = |control| match control {
            NativeControl::Compact | NativeControl::UsagePanel | NativeControl::McpPanel => {
                self.initialized
            }
            NativeControl::ModelPicker => self.initialized && !self.available_models.is_empty(),
            _ => false,
        };
        self.commands
            .replace(with_builtins(&value).map(|commands| {
                place_commands(
                    commands,
                    crate::manifest::known_commands(),
                    version.as_ref(),
                    &supports,
                )
            }))?;
        Ok(AdapterEvent::Absorbed)
    }

    pub(in crate::runtime) fn begin_prompt(
        &mut self,
        prompt: &Prompt,
        turn_key: &str,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let listed = self.commands.snapshot();
        let command = prompt.command_revision.and_then(|revision| {
            let text = prompt.as_str();
            let listed = listed.find(revision, text)?;
            let rest = text[1..].trim_start().strip_prefix(&listed.name)?.trim();
            Some((listed.dispatch.clone(), listed.name.as_str(), rest))
        });
        let command_turn =
            prompt.action.is_none() && matches!(command, Some((CommandDispatch::CommandTurn, ..)));
        let (request, fields) = match (&prompt.action, command) {
            (Some(SessionAction::Compact {}), _) => (Request::Compact, Value::Null),
            (Some(SessionAction::Review { .. }), _) => {
                return Err(AdapterRuntimeError::UnsupportedCommand);
            }
            (None, Some((CommandDispatch::Builtin, COMPACT, ""))) => {
                (Request::Compact, Value::Null)
            }
            (None, Some((CommandDispatch::Builtin, COMPACT, instructions))) => (
                Request::Compact,
                json!({"customInstructions": instructions}),
            ),
            (None, _) => (Request::Prompt, prompt_fields(prompt)?),
        };
        let command = command_turn || request == Request::Compact;
        let outbound =
            (self.translator).begin_turn(turn_key.to_owned(), request, fields, command)?;
        let egress = self.reserve(outbound)?;
        self.configuration_dirty |= command_turn;
        Ok(egress)
    }
}
