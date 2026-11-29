use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId};
use sage_acp_protocol::scheduler::RuntimeOwner;
use serde::Serialize;

const MAX_SLOTS: usize = 64;

/// Tells the WebView that one live session completed an MCP refresh and its
/// server inventory should be reloaded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct McpChangedV1 {
    pub(crate) schema_version: u8,
    pub(crate) sage_project_id: SageProjectId,
    pub(crate) sage_chat_id: SageChatId,
    pub(crate) sage_agent_session_id: SageAgentSessionId,
    pub(crate) runtime_epoch: RuntimeEpoch,
    pub(crate) revision: u64,
}

pub(crate) type McpNoticeSink = Arc<dyn Fn(McpChangedV1) + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SlotKey {
    project_id: SageProjectId,
    chat_id: SageChatId,
    session_id: SageAgentSessionId,
}

impl SlotKey {
    fn from_owner(owner: &RuntimeOwner) -> Self {
        Self {
            project_id: owner.project_id.clone(),
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
        }
    }
}

struct Slot {
    owner: RuntimeOwner,
    revision: u64,
}

#[derive(Default)]
struct State {
    slots: HashMap<SlotKey, Slot>,
    sink: Option<McpNoticeSink>,
}

/// Bounded per-runtime notification channel for background MCP status refreshes.
#[derive(Default)]
pub(crate) struct McpChannel(Mutex<State>);

impl McpChannel {
    pub(crate) fn set_sink(&self, sink: McpNoticeSink) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .sink = Some(sink);
    }

    pub(crate) fn attach(&self, owner: &RuntimeOwner) {
        let mut guard = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = SlotKey::from_owner(owner);
        if !guard.slots.contains_key(&key) && guard.slots.len() >= MAX_SLOTS {
            return;
        }
        guard.slots.insert(
            key,
            Slot {
                owner: owner.clone(),
                revision: 0,
            },
        );
    }

    pub(crate) fn update(&self, owner: &RuntimeOwner, revision: u64) {
        if revision == 0 {
            return;
        }
        let sink = {
            let mut guard = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let key = SlotKey::from_owner(owner);
            let Some(slot) = guard.slots.get_mut(&key) else {
                return;
            };
            if slot.owner != *owner || slot.revision >= revision {
                return;
            }
            slot.revision = revision;
            guard.sink.clone()
        };
        if let Some(sink) = sink {
            sink(McpChangedV1 {
                schema_version: 1,
                sage_project_id: owner.project_id.clone(),
                sage_chat_id: owner.chat_id.clone(),
                sage_agent_session_id: owner.session_id.clone(),
                runtime_epoch: owner.runtime_epoch,
                revision,
            });
        }
    }

    pub(crate) fn clear(&self, owner: &RuntimeOwner) {
        let mut guard = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = SlotKey::from_owner(owner);
        if guard
            .slots
            .get(&key)
            .is_some_and(|slot| slot.owner == *owner)
        {
            guard.slots.remove(&key);
        }
    }

    pub(crate) fn clear_all(&self) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .slots
            .clear();
    }
}
