//! Slash-command wire/metadata conversion helpers.

use sage_acp_core::{AvailableCommand, CommandDispatch, CommandSource, NativeControl};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashCommandEntry {
    pub name: String,
    pub description: String,
    pub hint: Option<String>,
    pub source_label: Option<String>,
    pub is_sage_builtin: bool,
    pub is_action: bool,
    pub native_control: Option<NativeControl>,
}

pub(crate) fn draft_dispatch_is_panel(value: &serde_json::Value) -> bool {
    value.get("panel").is_some()
        || value
            .pointer("/dispatch/kind")
            .or_else(|| value.get("dispatch"))
            .and_then(serde_json::Value::as_str)
            == Some("panel")
        || value.pointer("/dispatch/panel").is_some()
}

pub(crate) fn draft_dispatch_is_action(value: &serde_json::Value) -> bool {
    value
        .pointer("/dispatch/kind")
        .or_else(|| value.get("dispatch"))
        .and_then(serde_json::Value::as_str)
        == Some("action")
}

pub(crate) fn cold_native_control_meta(
    ctrl: NativeControl,
) -> Option<(&'static str, Option<&'static str>)> {
    match ctrl {
        NativeControl::GoalEditor => Some((
            "Set, pause, or clear a long-running goal",
            Some("<objective>"),
        )),
        NativeControl::ModelPicker => Some(("Choose harness model", None)),
        NativeControl::EffortPicker => Some(("Choose thinking effort", None)),
        NativeControl::AccessMenu => Some(("Choose access permissions", None)),
        NativeControl::NewChat => Some(("Start a fresh chat session", None)),
        _ => None,
    }
}

pub(crate) fn from_available_command(cmd: &AvailableCommand) -> SlashCommandEntry {
    let source_label = cmd.source_label.clone().or_else(|| {
        Some(match cmd.source {
            CommandSource::Builtin => "Built-in".to_owned(),
            CommandSource::Skill => "Skill".to_owned(),
            CommandSource::Plugin => "Plugin".to_owned(),
            CommandSource::Prompt => "Prompt".to_owned(),
            CommandSource::Extension => "Extension".to_owned(),
            CommandSource::Mcp => "MCP".to_owned(),
            CommandSource::Harness => "Harness".to_owned(),
        })
    });
    SlashCommandEntry {
        name: cmd.name.clone(),
        description: if cmd.description.is_empty() {
            "Harness command".to_owned()
        } else {
            cmd.description.clone()
        },
        hint: cmd.input_hint.clone(),
        source_label,
        is_sage_builtin: false,
        is_action: matches!(cmd.dispatch, CommandDispatch::Action),
        native_control: cmd.placement.control,
    }
}
