use serde_json::Value;

use super::{
    RequestKind, ResourceMapper,
    support::{command_cwd, sanitized_command_line},
};
use sage_acp_core::{
    BackgroundTerminal, MAX_BACKGROUND_TERMINALS, NativeRpcReply, TERMINAL_COMMAND_BYTES,
    valid_handle,
};

pub(super) fn reply<M: ResourceMapper + ?Sized>(
    kind: RequestKind,
    result: &Value,
    mapper: &M,
    adapter: &super::CodexAdapter,
) -> Option<NativeRpcReply> {
    let result = result.as_object()?;
    match kind {
        RequestKind::TerminalsList => Some(NativeRpcReply::BackgroundTerminals(
            result
                .get("data")?
                .as_array()?
                .iter()
                .filter_map(|terminal| listed(terminal, mapper, adapter))
                .take(MAX_BACKGROUND_TERMINALS)
                .collect(),
        )),
        RequestKind::TerminalsStop => result
            .get("terminated")?
            .is_boolean()
            .then_some(NativeRpcReply::TerminalsStopped),
        RequestKind::TerminalsStopAll => Some(NativeRpcReply::TerminalsStopped),
        _ => None,
    }
}

fn listed<M: ResourceMapper + ?Sized>(
    terminal: &Value,
    mapper: &M,
    adapter: &super::CodexAdapter,
) -> Option<BackgroundTerminal> {
    let terminal = terminal.as_object()?;
    let handle = terminal
        .get("processId")?
        .as_str()
        .filter(|handle| valid_handle(handle))?;
    let explicit_bg = terminal
        .get("background")
        .or_else(|| terminal.get("backgrounded"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !explicit_bg && adapter.is_active_foreground_process(handle) {
        return None;
    }
    let mut command = sanitized_command_line(terminal.get("command")?.as_str()?).ok()?;
    if command.len() > TERMINAL_COMMAND_BYTES {
        let mut end = TERMINAL_COMMAND_BYTES;
        while !command.is_char_boundary(end) {
            end -= 1;
        }
        command.truncate(end);
    }
    Some(BackgroundTerminal {
        handle: handle.to_owned(),
        command,
        cwd: command_cwd(terminal, mapper),
    })
}

impl Drop for super::CodexAdapter {
    fn drop(&mut self) {
        if let Some(thread) = self.bound_thread_id() {
            sage_acp_core::forget_session(thread);
        }
    }
}
