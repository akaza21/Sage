use super::super::super::state::ExternalKind;
use super::super::items::normalize_file_changes;
use super::super::{
    CodexAdapter, IncomingEvent, IngressDisposition, IngressError, ItemUpdateMode, ResourceMapper,
    asked_in_message, files_to_approve, normalize_item, normalize_materialized_command,
    support::{expect_thread_and_turn, identity, text},
};
use super::{child_thread, provisional};
use sage_acp_protocol::{
    intent::NormalizedPayload,
    lifecycle::{ItemLifecycle, TerminalUpdate, ToolState},
};
use serde_json::{Map, Value};

pub(super) fn item_event<M: ResourceMapper + ?Sized>(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
    requested: ItemLifecycle,
    mapper: &M,
    declarations: &sage_acp_protocol::declared_test::DeclaredTestCommands,
) -> Result<IngressDisposition, IngressError> {
    if adapter.has_provisional_turn() {
        return provisional::verify_first_user_message(adapter, params, requested);
    }
    let turn = expect_thread_and_turn(adapter, params)?;
    let item = params
        .get("item")
        .and_then(Value::as_object)
        .ok_or(IngressError::Malformed)?;
    let external = text(item, "id", 512)?;
    if adapter.turn_is_terminal(turn) && !adapter.item_is_terminal(turn, external) {
        return Ok(IngressDisposition::IgnoredLate);
    }
    let command = (item.get("type").and_then(Value::as_str) == Some("commandExecution"))
        .then(|| {
            adapter.materialize_command_item(
                turn,
                external,
                item,
                mapper,
                declarations,
                requested.is_terminal(),
            )
        })
        .transpose()?;
    let file_change = item.get("type").and_then(Value::as_str) == Some("fileChange")
        && (requested.is_terminal()
            || item
                .get("changes")
                .and_then(Value::as_array)
                .is_some_and(|changes| !changes.is_empty()));
    if file_change {
        let files = (!requested.is_terminal())
            .then(|| files_to_approve(item, &mapper.lexical_roots()))
            .flatten();
        adapter.note_files_awaiting_approval(text(params, "threadId", 512)?, external, files);
        let entries = normalize_file_changes(item, mapper, requested.is_terminal())?;
        let first_lifecycle = entries
            .first()
            .and_then(|entry| entry.diff.2)
            .unwrap_or(requested);
        if first_lifecycle.is_terminal() {
            match adapter
                .accept_item_terminal(turn, external, first_lifecycle)
                .map_err(identity)?
            {
                TerminalUpdate::NoOp => return Ok(IngressDisposition::DuplicateTerminal),
                TerminalUpdate::Conflict => return Err(IngressError::TerminalConflict),
                TerminalUpdate::Apply => {}
            }
        }
        let child_thread_id = child_thread::native_id(item, params)?;
        if let Some(child) = &child_thread_id {
            adapter.learn_bound_child(child.as_str());
        }
        let mut events = Vec::with_capacity(entries.len() * 3);
        for (index, entry) in entries.into_iter().enumerate() {
            let diff_external = if index == 0 {
                external.to_owned()
            } else {
                format!("{external}:file:{index}")
            };
            let edit_external = if index == 0 {
                format!("{external}:edit")
            } else {
                format!("{external}:edit:{index}")
            };
            if let Some((edit_payload, edit_tool_state, edit_terminal)) = entry.edit_tool
                && let Ok(edit_id) =
                    adapter.scoped_in_turn(ExternalKind::Item, turn, &edit_external)
            {
                let edit_lifecycle = edit_terminal.unwrap_or(requested);
                if let Some(child) = &child_thread_id {
                    events.push(IncomingEvent::ChildThreadItem {
                        id: edit_id,
                        lifecycle: edit_lifecycle,
                        payload: edit_payload,
                        child_thread_id: child.clone(),
                    });
                } else {
                    events.push(IncomingEvent::Item {
                        id: edit_id,
                        lifecycle: edit_lifecycle,
                        tool_state: edit_tool_state,
                        payload: edit_payload,
                        update_mode: ItemUpdateMode::Replace,
                    });
                }
            }
            let (diff_payload, diff_tool_state, diff_terminal) = entry.diff;
            let diff_lifecycle = diff_terminal.unwrap_or(requested);
            let diff_id = adapter
                .scoped_in_turn(ExternalKind::Item, turn, &diff_external)
                .map_err(identity)?;
            let pair_event = entry.pair.map(|pair| IncomingEvent::FilePair {
                id: diff_id.clone(),
                old_text: pair.old_text,
                new_text: pair.new_text,
            });
            match &child_thread_id {
                Some(child) => events.push(IncomingEvent::ChildThreadItem {
                    id: diff_id,
                    lifecycle: diff_lifecycle,
                    payload: diff_payload,
                    child_thread_id: child.clone(),
                }),
                None => events.push(IncomingEvent::Item {
                    id: diff_id,
                    lifecycle: diff_lifecycle,
                    tool_state: diff_tool_state,
                    payload: diff_payload,
                    update_mode: ItemUpdateMode::Replace,
                }),
            }
            events.extend(pair_event);
        }
        return Ok(IngressDisposition::Events(events));
    }
    let normalized = match command.as_ref() {
        Some(command) => Some(normalize_materialized_command(command)?),
        None => normalize_item(item, requested, mapper)?,
    };
    let Some((mut payload, tool_state, terminal)) = normalized else {
        return Ok(IngressDisposition::Events(vec![]));
    };
    let lifecycle = terminal.unwrap_or(requested);
    if lifecycle.is_terminal() {
        match adapter
            .accept_item_terminal(turn, external, lifecycle)
            .map_err(identity)?
        {
            TerminalUpdate::NoOp => return Ok(IngressDisposition::DuplicateTerminal),
            TerminalUpdate::Conflict => return Err(IngressError::TerminalConflict),
            TerminalUpdate::Apply => {}
        }
    }
    if matches!(payload, NormalizedPayload::CompactionNotice)
        && adapter.record_compaction(turn, false).is_none()
    {
        return Ok(IngressDisposition::IgnoredLate);
    }
    if let Some(command) = command {
        if let (Some(process), Some(thread)) = (
            item.get("processId").and_then(Value::as_str),
            params.get("threadId").and_then(Value::as_str),
        ) {
            sage_acp_core::remember(
                thread,
                process,
                sage_acp_core::OutputSource::CommandItem {
                    external_item_id: external.to_owned(),
                },
            );
        }
        if lifecycle.is_terminal() {
            adapter.remove_command_item(external);
        } else {
            adapter.commit_command_item(turn, external, command)?;
        }
    }
    let child_thread_id = child_thread::native_id(item, params)?;
    if let Some(child) = &child_thread_id {
        adapter.learn_bound_child(child.as_str());
    }
    adapter.enrich_subagent_payload(&mut payload);
    adapter.learn_child_threads(&payload);
    if item.get("type").and_then(Value::as_str) == Some("mcpToolCall") {
        if lifecycle.is_terminal() || tool_state != Some(ToolState::InProgress) {
            adapter.forget_running_mcp_tool(external);
        } else if child_thread_id.is_none() {
            adapter.track_running_mcp_tool(turn, external, &payload);
        }
    }
    let mut events = match item.get("questions") {
        Some(questions) if child_thread_id.is_none() => {
            asked_in_message(adapter, turn, external, questions)?
        }
        _ => Vec::new(),
    };
    let id = adapter
        .scoped_in_turn(ExternalKind::Item, turn, external)
        .map_err(identity)?;
    events.push(match child_thread_id {
        Some(child_thread_id) => IncomingEvent::ChildThreadItem {
            id,
            lifecycle,
            payload,
            child_thread_id,
        },
        None => IncomingEvent::Item {
            id,
            lifecycle,
            tool_state,
            payload,
            update_mode: ItemUpdateMode::Replace,
        },
    });
    Ok(IngressDisposition::Events(events))
}
