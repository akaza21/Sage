use super::{
    AvailableCommand, CommandDispatch, CommandPanel, CommandSource, CommandState, parse_acp,
};
use crate::adapter::AdapterRuntimeError;
use serde_json::Value;

pub fn update_commands(
    value: &Value,
    session: &str,
    commands: &CommandState,
) -> Result<bool, AdapterRuntimeError> {
    if value["params"]["update"]["sessionUpdate"] != "available_commands_update" {
        return Ok(false);
    }
    if value["jsonrpc"] != "2.0"
        || value["method"] != "session/update"
        || value.get("id").is_some()
        || value.get("result").is_some()
        || value.get("error").is_some()
        || value["params"]["sessionId"].as_str() != Some(session)
    {
        return Err(AdapterRuntimeError::Frame);
    }
    commands.replace(parse_acp(&value["params"]["update"]["availableCommands"]))?;
    Ok(true)
}

pub fn panel(
    name: &str,
    description: &str,
    panel: CommandPanel,
) -> Result<AvailableCommand, AdapterRuntimeError> {
    AvailableCommand::new(
        name,
        description,
        None,
        CommandSource::Builtin,
        CommandDispatch::Panel(panel),
    )
}
