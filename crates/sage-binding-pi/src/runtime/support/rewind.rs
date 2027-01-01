//! Pi in-place conversation rewind (`fork { entryId }`) and active-branch `entryId` capture.

use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
};

use serde::Deserialize;
use serde_json::Value;

use crate::{NativeCommand, NativeRequest, session_file_key};
use sage_acp_core::{AdapterEgress, AdapterRuntimeError, NativeRpcReply, OrAdapterError};
use sage_acp_protocol::{
    contract::RequiredText, intent::ExternalId, session_control::ConversationTarget,
};

use super::{
    super::PiRuntime,
    fork::{Fork, ForkStep, resolve_fork_entry},
};

const MAX_PI_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TAIL_BYTES: u64 = 512 * 1024;
const MAX_LINE_BYTES: usize = 256 * 1024;
const MAX_TAIL_ENTRIES: usize = 4_096;

#[derive(Deserialize)]
struct PiJsonlEntry<'a> {
    #[serde(rename = "type", default)]
    kind: Option<&'a str>,
    #[serde(default)]
    id: Option<&'a str>,
    #[serde(rename = "parentId", default)]
    parent_id: Option<&'a str>,
    #[serde(default)]
    message: Option<PiEntryMessage<'a>>,
}

#[derive(Deserialize)]
struct PiEntryMessage<'a> {
    #[serde(default)]
    role: Option<&'a str>,
}

impl PiRuntime {
    pub(in crate::runtime) fn begin_rewind(
        &mut self,
        target: ConversationTarget,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.fork.is_some() || self.active_turn.is_some() {
            return Err(AdapterRuntimeError::Operation);
        }
        self.retry_fork_cleanup();
        let home = self.home_path().or_operation()?;
        let egress = self.begin_native(NativeRequest::ForkMessages)?;
        let command_id = self.command_id(&egress)?;
        self.fork = Some(Fork {
            step: ForkStep::SelectingRewind { home, target },
            command_id,
        });
        Ok(egress)
    }

    pub(super) fn rewind_reply(
        &mut self,
        step: ForkStep,
        command: NativeCommand,
        data: Option<Value>,
        awaited: bool,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        let cancelled = data.as_ref().map(|data| data["cancelled"].as_bool());
        let (next_step, request) = match (step, command) {
            (ForkStep::SelectingRewind { home, target }, NativeCommand::ForkMessages) => {
                let entry = data
                    .as_ref()
                    .and_then(|data| resolve_fork_entry(data, &target));
                let Some((entry_id, is_first)) = entry else {
                    self.fork = None;
                    return Ok(self.answer_fork(awaited, NativeRpcReply::Rejected));
                };
                (
                    ForkStep::Rewinding { home, is_first },
                    NativeRequest::Fork { entry_id },
                )
            }
            (ForkStep::Rewinding { home, is_first }, NativeCommand::Fork) => match cancelled {
                Some(Some(true)) if is_first => {
                    self.fork = None;
                    return Ok(self.answer_fork(awaited, NativeRpcReply::Controlled(None)));
                }
                None | Some(Some(true)) => {
                    self.fork = None;
                    return Ok(self.answer_fork(awaited, NativeRpcReply::Rejected));
                }
                Some(Some(false)) => (
                    ForkStep::ReadingRewind { home, is_first },
                    NativeRequest::ForkState,
                ),
                Some(None) => return Err(self.lost_fork()),
            },
            (ForkStep::ReadingRewind { home, is_first }, NativeCommand::ForkState) => {
                let new_file = data
                    .as_ref()
                    .and_then(|state| state.get("sessionFile"))
                    .and_then(Value::as_str);
                let new_key = new_file.and_then(session_file_key);
                let home_key = session_file_key(&home);
                let empty_prefix = new_file
                    .map(Path::new)
                    .filter(|path| path.is_file())
                    .is_some_and(|path| !session_file_has_messages(path));
                if is_first && (new_file.is_none() || new_key == home_key || empty_prefix) {
                    self.commands_discovered = false;
                    self.fork = None;
                    return Ok(self.answer_fork(awaited, NativeRpcReply::Controlled(None)));
                }
                let Some(new_ext) = new_key
                    .filter(|key| Some(*key) != home_key)
                    .and_then(|key| ExternalId::new("externalSessionId", key).ok())
                else {
                    self.fork = None;
                    return Ok(self.answer_fork(awaited, NativeRpcReply::Rejected));
                };
                self.external_session = Some(new_ext.clone());
                self.session_file =
                    new_file.and_then(|file| RequiredText::new("sessionFile", file).ok());
                if let Some(dir) = new_file.and_then(|file| Path::new(file).parent()) {
                    self.session_dir = Some(dir.to_path_buf());
                }
                self.commands_discovered = false;
                self.fork = None;
                return Ok(self.answer_fork(awaited, NativeRpcReply::RewoundTo(new_ext)));
            }
            _ => return Err(self.lost_fork()),
        };
        self.continue_fork_step(next_step, request, awaited)
    }

    pub(in crate::runtime) fn capture_turn_entry_id(&self) -> Option<ExternalId> {
        let path = self.home_path()?;
        latest_active_user_entry_id(Path::new(&path))
    }
}

/// Walks the active `parentId` branch from the tail of a Pi JSONL session file
/// to recover the latest user message's native `entryId`.
fn latest_active_user_entry_id(path: &Path) -> Option<ExternalId> {
    let mut entries: HashMap<String, (Option<String>, bool)> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut last_id: Option<String> = None;

    read_bounded_tail_lines(path, true, |line| {
        let Ok(parsed) = serde_json::from_slice::<PiJsonlEntry<'_>>(line) else {
            return true;
        };
        if parsed.kind == Some("session") {
            return true;
        }
        let Some(id) = parsed.id.filter(|id| !id.is_empty() && id.len() <= 512) else {
            return true;
        };
        let parent = parsed
            .parent_id
            .filter(|id| !id.is_empty() && id.len() <= 512)
            .map(str::to_owned);
        let is_user = parsed.kind == Some("message")
            && parsed.message.and_then(|msg| msg.role) == Some("user");
        let id_owned = id.to_owned();
        entries.insert(id_owned.clone(), (parent, is_user));
        order.push(id_owned.clone());
        last_id = Some(id_owned);
        true
    })?;

    let mut visited = HashSet::new();
    let mut cursor = last_id.as_deref();
    for _ in 0..MAX_TAIL_ENTRIES {
        let Some(id) = cursor else {
            break;
        };
        if !visited.insert(id) {
            return None;
        }
        let Some((parent, is_user)) = entries.get(id) else {
            break;
        };
        if *is_user {
            return ExternalId::new("entryId", id).ok();
        }
        cursor = parent.as_deref();
    }

    order
        .iter()
        .rev()
        .find(|id| {
            entries
                .get(id.as_str())
                .is_some_and(|(_, is_user)| *is_user)
        })
        .and_then(|id| ExternalId::new("entryId", id.as_str()).ok())
}

fn session_file_has_messages(path: &Path) -> bool {
    let mut has_message = false;
    let _ = read_bounded_tail_lines(path, false, |line| {
        if let Ok(parsed) = serde_json::from_slice::<PiJsonlEntry<'_>>(line)
            && parsed.kind == Some("message")
        {
            has_message = true;
            return false;
        }
        true
    });
    has_message
}

fn read_bounded_tail_lines(
    path: &Path,
    from_tail: bool,
    mut visit: impl FnMut(&[u8]) -> bool,
) -> Option<()> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 || len > MAX_PI_FILE_BYTES {
        return None;
    }
    let clipped = from_tail && len > MAX_TAIL_BYTES;
    if clipped {
        file.seek(SeekFrom::Start(len - MAX_TAIL_BYTES)).ok()?;
    }
    let mut reader = BufReader::new(file.take(MAX_TAIL_BYTES));
    let mut line = Vec::new();
    if clipped {
        let _ = (&mut reader)
            .take((MAX_LINE_BYTES + 1) as u64)
            .read_until(b'\n', &mut line)
            .ok()?;
    }
    for _ in 0..MAX_TAIL_ENTRIES {
        line.clear();
        let read = (&mut reader)
            .take((MAX_LINE_BYTES + 1) as u64)
            .read_until(b'\n', &mut line)
            .ok()?;
        if read == 0 {
            break;
        }
        if read > MAX_LINE_BYTES {
            continue;
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        if !visit(&line) {
            break;
        }
    }
    Some(())
}
