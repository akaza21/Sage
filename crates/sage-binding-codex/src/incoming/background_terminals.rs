use serde_json::Value;

use super::{
    RequestKind, ResourceMapper,
    support::{mapped_path, sanitized_command_line},
};
use sage_acp_core::{
    BackgroundTerminal, MAX_BACKGROUND_TERMINALS, MessageFields, NativeRpcReply,
    TERMINAL_COMMAND_BYTES, valid_handle,
};
use sage_core::text::truncate_utf8;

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
                .list("data")?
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
        .text("processId")
        .filter(|handle| valid_handle(handle))?;
    if adapter.is_active_foreground_process(handle) {
        return None;
    }
    let mut command = sanitized_command_line(terminal.text("command")?).ok()?;
    truncate_utf8(&mut command, TERMINAL_COMMAND_BYTES);
    Some(BackgroundTerminal {
        handle: handle.to_owned(),
        command,
        cwd: mapped_path(terminal.text("cwd"), mapper),
    })
}

impl Drop for super::CodexAdapter {
    fn drop(&mut self) {
        if let Some(thread) = self.bound_thread_id() {
            sage_acp_core::forget_session(thread);
        }
    }
}
