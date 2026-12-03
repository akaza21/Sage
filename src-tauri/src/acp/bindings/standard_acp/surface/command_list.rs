use crate::acp::bindings::adapter::AdapterRuntimeError;
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId},
    scheduler::RuntimeOwner,
};
use serde::Serialize;
use std::sync::{Arc, Mutex};

/// Room for a harness with many skills, plugins and MCP prompts; the byte
/// cap bounds the list's memory whatever the count.
pub(crate) const MAX_COMMANDS: usize = 512;
pub(crate) const MAX_COMMAND_BYTES: usize = 256 * 1024;

mod entry;
pub(crate) mod placement;
mod refresh;
pub(crate) use entry::*;

/// Curated commands survive admission ahead of other built-ins and external commands.
fn priority(command: &AvailableCommand) -> u8 {
    if command.placement.known {
        0
    } else if command.source == CommandSource::Builtin {
        1
    } else {
        2
    }
}

fn admit(mut commands: Vec<AvailableCommand>) -> (Vec<AvailableCommand>, u32) {
    commands.sort_by_key(priority);
    let mut bytes = 0;
    let mut names = std::collections::HashSet::new();
    let mut indices = Vec::new();
    let mut omitted: u32 = 0;
    let mut full = false;
    for (index, command) in commands.iter().enumerate() {
        if !names.insert(command.name.as_str()) {
            continue;
        }
        let next = bytes + command.listed_bytes();
        if full || indices.len() == MAX_COMMANDS || next > MAX_COMMAND_BYTES {
            full = true;
            omitted = omitted.saturating_add(1);
            continue;
        }
        bytes = next;
        indices.push(index);
    }
    drop(names);
    let mut indices = indices.into_iter().peekable();
    let kept = commands
        .into_iter()
        .enumerate()
        .filter_map(|(index, command)| indices.next_if_eq(&index).map(|_| command))
        .collect();
    (kept, omitted)
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct CommandList {
    pub(crate) revision: u64,
    #[serde(skip)]
    refresh_requested: bool,
    #[serde(skip)]
    refresh_after_turn: bool,
    pub(crate) commands: Vec<AvailableCommand>,
    pub(crate) omitted: u32,
    #[serde(rename = "terminalHandoff", skip_serializing_if = "Option::is_none")]
    pub(crate) terminal_handoff: Option<placement::TerminalHandoff>,
}

impl CommandList {
    /// A failed parse still counts as a new revision and leaves the list empty, so stale command
    /// authority is never usable.
    pub(crate) fn replace(
        &mut self,
        parsed: Result<Vec<AvailableCommand>, AdapterRuntimeError>,
    ) -> Result<(), AdapterRuntimeError> {
        match parsed {
            Ok(commands) => {
                let (commands, omitted) = admit(commands);
                if self.revision == 0 || self.commands != commands || self.omitted != omitted {
                    self.next_revision()?;
                    self.commands = commands;
                    self.omitted = omitted;
                }
                Ok(())
            }
            Err(error) => {
                self.commands = Vec::new();
                self.omitted = 0;
                self.next_revision()?;
                Err(error)
            }
        }
    }

    fn next_revision(&mut self) -> Result<(), AdapterRuntimeError> {
        self.revision = self
            .revision
            .checked_add(1)
            .filter(|revision| *revision <= 9_007_199_254_740_991)
            .ok_or(AdapterRuntimeError::Operation)?;
        Ok(())
    }
    pub(crate) fn find(&self, revision: u64, text: &str) -> Option<&AvailableCommand> {
        let name = text.strip_prefix('/')?.split_whitespace().next()?;
        (revision == self.revision)
            .then(|| self.commands.iter().find(|c| c.name == name))
            .flatten()
    }
    pub(crate) fn validate(&self, revision: u64, text: &str) -> Result<(), AdapterRuntimeError> {
        self.find(revision, text)
            .map(|_| ())
            .ok_or(AdapterRuntimeError::UnsupportedCommand)
    }
}

/// Shared with the runtime lane so process/project teardown revokes and frees
/// command data even when a failed driver remains retained for recovery.
pub(crate) struct CommandState(Mutex<Option<CommandList>>);
impl Default for CommandState {
    fn default() -> Self {
        Self(Mutex::new(Some(CommandList::default())))
    }
}
impl CommandState {
    /// Projects the binding's curated terminal handoff onto the shown list. It
    /// keeps the revision: a typed send reads the list afresh, and a pick made
    /// from the shown list must still run.
    pub(crate) fn update_terminal_handoff(
        &self,
        metadata: &'static placement::TerminalMetadata,
        session: Option<&str>,
    ) {
        let mut list = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(list) = list.as_mut() {
            metadata.update(&mut list.terminal_handoff, session);
        }
    }
    pub(crate) fn unsupported() -> Arc<Self> {
        static EMPTY: std::sync::OnceLock<Arc<CommandState>> = std::sync::OnceLock::new();
        Arc::clone(EMPTY.get_or_init(|| Arc::new(CommandState(Mutex::new(None)))))
    }
    pub(crate) fn replace(
        &self,
        parsed: Result<Vec<AvailableCommand>, AdapterRuntimeError>,
    ) -> Result<(), AdapterRuntimeError> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_mut()
            .ok_or(AdapterRuntimeError::Operation)?
            .replace(parsed)
    }
    /// Takes a binding's new list unless it equals the shown one, so an
    /// unchanged list keeps its revision and a pick made from it still runs.
    pub(crate) fn replace_if_changed(
        &self,
        commands: Vec<AvailableCommand>,
    ) -> Result<(), AdapterRuntimeError> {
        self.replace(Ok(commands))
    }
    pub(crate) fn snapshot(&self) -> CommandList {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .unwrap_or_default()
    }
    /// Refresh catalog-derived controls when their configuration or capabilities change.
    pub(crate) fn recompute_placement(
        &self,
        table: &placement::KnownCommandTable,
        running: Option<&crate::acp::bindings::release_version::ReleaseVersion>,
        supports: &dyn Fn(placement::NativeControl) -> bool,
    ) -> Result<(), AdapterRuntimeError> {
        let mut list = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let list = list.as_mut().ok_or(AdapterRuntimeError::Operation)?;
        if placement::recompute_placement(&mut list.commands, table, running, supports) {
            list.next_revision()?;
        }
        Ok(())
    }
    pub(crate) fn has(&self, name: &str) -> bool {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_some_and(|list| list.commands.iter().any(|command| command.name == name))
    }
    pub(crate) fn revision(&self) -> Option<u64> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|list| list.revision)
    }
    pub(crate) fn validate(&self, revision: u64, text: &str) -> Result<(), AdapterRuntimeError> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .ok_or(AdapterRuntimeError::Operation)?
            .validate(revision, text)
    }
    pub(crate) fn command(
        &self,
        revision: u64,
        text: &str,
    ) -> Result<AvailableCommand, AdapterRuntimeError> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .ok_or(AdapterRuntimeError::Operation)?
            .find(revision, text)
            .cloned()
            .ok_or(AdapterRuntimeError::UnsupportedCommand)
    }
    fn close(&self) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
    }
}

/// Tells the WebView that one live owner has a new catalog revision; no command data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CommandsChangedV1 {
    pub(crate) schema_version: u8,
    pub(crate) sage_project_id: SageProjectId,
    pub(crate) sage_chat_id: SageChatId,
    pub(crate) sage_agent_session_id: SageAgentSessionId,
    pub(crate) runtime_epoch: RuntimeEpoch,
    pub(crate) revision: u64,
}

pub(crate) type CommandNoticeSink = Arc<dyn Fn(CommandsChangedV1) + Send + Sync>;

struct Slot {
    owner: RuntimeOwner,
    state: Arc<CommandState>,
    announced: u64,
}

/// One slot per bounded live runtime lane. Old epochs cannot publish or clear a new owner.
#[derive(Default)]
pub(crate) struct CommandChannel {
    slot: Mutex<Option<Slot>>,
    sink: Mutex<Option<CommandNoticeSink>>,
}
impl CommandChannel {
    fn slot(&self) -> std::sync::MutexGuard<'_, Option<Slot>> {
        self.slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub(crate) fn set_sink(&self, sink: CommandNoticeSink) {
        *self
            .sink
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sink);
    }
    pub(crate) fn reserve(&self, owner: RuntimeOwner) {
        let mut slot = self.slot();
        if let Some(previous) = slot.take() {
            previous.state.close();
        }
        *slot = Some(Slot {
            owner,
            state: Arc::default(),
            announced: 0,
        });
    }
    pub(crate) fn update(&self, owner: &RuntimeOwner, list: Arc<CommandState>) {
        let revision = {
            let mut slot = self.slot();
            let Some(current) = slot.as_mut().filter(|s| &s.owner == owner) else {
                return;
            };
            if !Arc::ptr_eq(&current.state, &list) {
                // Another list counts its revisions afresh (OpenCode can hand
                // over a new empty state), so its first revision is news.
                current.state.close();
                current.state = list;
                current.announced = 0;
            }
            match current.state.revision() {
                // Revision 0 is the empty list before any advertisement.
                Some(revision) if revision != 0 && revision != current.announced => {
                    current.announced = revision;
                    revision
                }
                _ => return,
            }
        };
        self.emit(owner, revision);
    }
    /// Announces commands already received during activation once the runtime
    /// slot is published and addressable by `list_acp_commands`.
    pub(crate) fn publish(&self, owner: &RuntimeOwner) {
        let revision = {
            let mut slot = self.slot();
            let Some(current) = slot.as_mut().filter(|s| &s.owner == owner) else {
                return;
            };
            match current.state.revision() {
                Some(revision) if revision != 0 => {
                    current.announced = revision;
                    revision
                }
                _ => return,
            }
        };
        self.emit(owner, revision);
    }
    fn emit(&self, owner: &RuntimeOwner, revision: u64) {
        let sink = self
            .sink
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(sink) = sink {
            sink(CommandsChangedV1 {
                schema_version: 1,
                sage_project_id: owner.project_id.clone(),
                sage_chat_id: owner.chat_id.clone(),
                sage_agent_session_id: owner.session_id.clone(),
                runtime_epoch: owner.runtime_epoch,
                revision,
            });
        }
    }
    pub(crate) fn snapshot(&self, owner: &RuntimeOwner) -> Option<Arc<CommandState>> {
        self.slot()
            .as_ref()
            .filter(|s| &s.owner == owner)
            .map(|s| Arc::clone(&s.state))
    }
    pub(crate) fn clear(&self, owner: &RuntimeOwner) {
        let mut slot = self.slot();
        if slot.as_ref().is_some_and(|s| &s.owner == owner)
            && let Some(previous) = slot.take()
        {
            previous.state.close();
        }
    }
    pub(crate) fn clear_all(&self) {
        if let Some(previous) = self.slot().take() {
            previous.state.close();
        }
    }
}

#[cfg(test)]
mod tests;
