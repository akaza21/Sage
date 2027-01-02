//! Extraction of ACP step-keyed `messageId` and `cursor_update` fork targets.

use serde_json::{Map, Value, json};

use sage_acp_core::MessageFields;
use sage_acp_protocol::intent::ExternalId;

const CURSOR_PREFIX: &str = "cursor:";

/// Per-turn tracker for ACP fork/rewind cursor targets.
///
/// ACP `cursor_update` ids (`cursor:<cursorId>`) take precedence over raw
/// step-keyed `messageId` values (`step-<n>`), and within each kind the latest
/// observed value in the turn wins so an inclusive fork retains the full turn.
#[derive(Debug, Default)]
pub(super) struct ForkCursor {
    message_id: Option<ExternalId>,
    cursor_id: Option<ExternalId>,
    completed: Option<ExternalId>,
}

impl ForkCursor {
    pub(super) fn observe_message_id(&mut self, update: &Map<String, Value>) -> Option<ExternalId> {
        let raw = update.text("messageId")?;
        let id = validate_native_id(raw)?;
        let changed = self.message_id.as_ref() != Some(&id);
        self.message_id = Some(id.clone());
        (self.cursor_id.is_none() && changed).then_some(id)
    }

    pub(super) fn observe_cursor_update(
        &mut self,
        update: &Map<String, Value>,
    ) -> Option<ExternalId> {
        let forkable = update
            .get("capabilities")
            .and_then(|caps| caps.get("fork"))
            .is_some_and(|value| matches!(value, Value::Bool(true) | Value::Object(_)));
        if !forkable {
            return None;
        }
        let raw = update.text("cursorId")?;
        let formatted = format!("{CURSOR_PREFIX}{raw}");
        let id = validate_native_id(&formatted)?;
        let changed = self.cursor_id.as_ref() != Some(&id);
        self.cursor_id = Some(id.clone());
        changed.then_some(id)
    }

    pub(super) fn finish_completed(&mut self) {
        self.completed = self.cursor_id.take().or_else(|| self.message_id.take());
        self.message_id = None;
        self.cursor_id = None;
    }

    pub(super) fn reset(&mut self) {
        self.message_id = None;
        self.cursor_id = None;
        self.completed = None;
    }

    pub(super) fn completed(&self) -> Option<&ExternalId> {
        self.completed.as_ref()
    }

    pub(super) fn take_completed(&mut self) -> Option<ExternalId> {
        self.completed.take()
    }
}

impl super::StandardAcpTranslator {
    pub fn completed_fork_cursor(&self) -> Option<&ExternalId> {
        self.fork_cursor.completed()
    }

    pub(crate) fn take_completed_fork_cursor(&mut self) -> Option<ExternalId> {
        self.fork_cursor.take_completed()
    }

    pub(super) fn push_message_cursor(
        &mut self,
        update: &Map<String, Value>,
        events: &mut Vec<super::AdapterEvent>,
    ) {
        if self.pending_prompt.is_some()
            && let Some(native) = self.fork_cursor.observe_message_id(update)
        {
            events.push(super::AdapterEvent::NativeTurn(native));
        }
    }

    pub(super) fn cursor_update(&mut self, update: &Map<String, Value>) -> super::AdapterEvent {
        if self.pending_prompt.is_some()
            && let Some(native) = self.fork_cursor.observe_cursor_update(update)
        {
            super::AdapterEvent::NativeTurn(native)
        } else {
            super::AdapterEvent::Absorbed
        }
    }
}

fn validate_native_id(raw: &str) -> Option<ExternalId> {
    if raw.is_empty() || raw.len() > 512 || raw.chars().any(char::is_control) {
        return None;
    }
    ExternalId::new("nativeTurnId", raw).ok()
}

/// Encodes `session/fork` JSON-RPC params for latest-turn fork (`target == None`),
/// ACP cursor fork (`"cursor:<cursorId>"` -> top-level `cursorId`), or
/// step-keyed `messageId` fork (`_meta.jetbrains.air.fork`).
pub(crate) fn encode_fork_params(
    session_id: &str,
    cwd: &str,
    mcp_servers: Value,
    target: Option<&str>,
) -> Value {
    let mut params = json!({
        "sessionId": session_id,
        "cwd": cwd,
        "mcpServers": mcp_servers,
    });
    if let Some(target) = target {
        if let Some(cursor_id) = target
            .strip_prefix(CURSOR_PREFIX)
            .filter(|id| !id.is_empty())
        {
            params["cursorId"] = Value::String(cursor_id.to_owned());
        } else if !target.is_empty() {
            params["_meta"] = json!({
                "jetbrains": {
                    "air": {
                        "fork": {
                            "version": 1,
                            "messageId": target,
                        }
                    }
                }
            });
        }
    }
    params
}
