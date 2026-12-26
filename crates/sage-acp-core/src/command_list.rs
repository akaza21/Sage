use crate::{adapter::AdapterRuntimeError, owner_channel::OwnerChannel};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_core::sync::lock;
use serde::Serialize;
use std::sync::{Arc, Mutex};

pub const MAX_COMMANDS: usize = 512;
pub const MAX_COMMAND_BYTES: usize = 256 * 1024;

mod entry;
pub(crate) mod placement;
mod refresh;
pub(crate) mod surface;
pub use entry::*;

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
pub struct CommandList {
    pub revision: u64,
    #[serde(skip)]
    refresh_requested: bool,
    #[serde(skip)]
    refresh_after_turn: bool,
    pub commands: Vec<AvailableCommand>,
    pub omitted: u32,
    #[serde(rename = "terminalHandoff", skip_serializing_if = "Option::is_none")]
    pub terminal_handoff: Option<placement::TerminalHandoff>,
}

impl CommandList {
    pub fn replace(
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
    pub fn find(&self, revision: u64, text: &str) -> Option<&AvailableCommand> {
        let name = text.strip_prefix('/')?.split_whitespace().next()?;
        (revision == self.revision)
            .then(|| self.commands.iter().find(|c| c.name == name))
            .flatten()
    }
}

pub struct CommandState(Mutex<Option<CommandList>>);
impl Default for CommandState {
    fn default() -> Self {
        Self(Mutex::new(Some(CommandList::default())))
    }
}
impl CommandState {
    pub fn update_terminal_handoff(
        &self,
        metadata: &'static placement::TerminalMetadata,
        session: Option<&str>,
    ) {
        let mut list = lock(&self.0);
        if let Some(list) = list.as_mut() {
            metadata.update(&mut list.terminal_handoff, session);
        }
    }
    pub fn unsupported() -> Arc<Self> {
        static EMPTY: std::sync::OnceLock<Arc<CommandState>> = std::sync::OnceLock::new();
        Arc::clone(EMPTY.get_or_init(|| Arc::new(CommandState(Mutex::new(None)))))
    }
    pub fn replace(
        &self,
        parsed: Result<Vec<AvailableCommand>, AdapterRuntimeError>,
    ) -> Result<(), AdapterRuntimeError> {
        lock(&self.0)
            .as_mut()
            .ok_or(AdapterRuntimeError::Operation)?
            .replace(parsed)
    }
    pub fn snapshot(&self) -> CommandList {
        lock(&self.0).clone().unwrap_or_default()
    }
    pub fn recompute_placement(
        &self,
        table: &placement::KnownCommandTable,
        running: Option<&crate::release_version::ReleaseVersion>,
        supports: &dyn Fn(placement::NativeControl) -> bool,
    ) -> Result<(), AdapterRuntimeError> {
        let mut list = lock(&self.0);
        let list = list.as_mut().ok_or(AdapterRuntimeError::Operation)?;
        if placement::recompute_placement(&mut list.commands, table, running, supports) {
            list.next_revision()?;
        }
        Ok(())
    }
    pub fn has(&self, name: &str) -> bool {
        lock(&self.0)
            .as_ref()
            .is_some_and(|list| list.commands.iter().any(|command| command.name == name))
    }
    pub fn revision(&self) -> Option<u64> {
        lock(&self.0).as_ref().map(|list| list.revision)
    }
    pub fn validate(&self, revision: u64, text: &str) -> Result<(), AdapterRuntimeError> {
        self.command(revision, text).map(drop)
    }
    pub fn command(
        &self,
        revision: u64,
        text: &str,
    ) -> Result<AvailableCommand, AdapterRuntimeError> {
        lock(&self.0)
            .as_ref()
            .ok_or(AdapterRuntimeError::Operation)?
            .find(revision, text)
            .cloned()
            .ok_or(AdapterRuntimeError::UnsupportedCommand)
    }
}

#[derive(Default)]
pub struct ListedCommands {
    state: Arc<CommandState>,
    announced: u64,
}

impl Drop for ListedCommands {
    fn drop(&mut self) {
        lock(&self.state.0).take();
    }
}

#[derive(Default)]
pub struct CommandChannel(OwnerChannel<ListedCommands>);

impl std::ops::Deref for CommandChannel {
    type Target = OwnerChannel<ListedCommands>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl CommandChannel {
    pub fn update(&self, owner: &RuntimeOwner, state: Arc<CommandState>) {
        self.change(owner, |listed| {
            if !Arc::ptr_eq(&listed.state, &state) {
                let announced = 0;
                *listed = ListedCommands { state, announced };
            }
            let revision = listed.state.revision().unwrap_or(0);
            revision != 0 && std::mem::replace(&mut listed.announced, revision) != revision
        });
    }
    pub fn publish(&self, owner: &RuntimeOwner) {
        self.change(owner, |listed| {
            listed.announced = listed.state.revision().unwrap_or(0);
            listed.announced != 0
        });
    }
    pub fn snapshot(&self, owner: &RuntimeOwner) -> Option<Arc<CommandState>> {
        self.read(owner, |listed| Arc::clone(&listed.state))
    }
}
