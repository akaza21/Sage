use serde_json::Value;

use crate::{NativeCommand, NativeRequest, Operation, session_file_key};
use sage_acp_core::{AdapterEgress, AdapterRuntimeError, NativeRpcReply, OrAdapterError};
use sage_acp_protocol::{intent::ExternalId, session_control::ConversationTarget};

use super::super::{PiRuntime, RequestKind};
use super::session::{SESSION_DIR_SCAN_LIMIT, session_path};

const MAX_TRACKED_FORKS: usize = 8;

pub(in crate::runtime) struct ForkCopy {
    key: Option<ExternalId>,
    cleanup_pending: bool,
}

#[derive(Debug)]
pub(in crate::runtime) struct Fork {
    pub(super) step: ForkStep,
    pub(super) command_id: String,
}

#[derive(Debug, Clone)]
pub(super) enum ForkStep {
    Selecting {
        home: String,
        target: sage_acp_protocol::session_control::ConversationTarget,
    },
    Cloning {
        home: String,
    },
    Reading {
        home: String,
    },
    Returning {
        home: String,
        fork: Option<String>,
    },
    SelectingRewind {
        home: String,
        target: sage_acp_protocol::session_control::ConversationTarget,
    },
    Rewinding {
        home: String,
        is_first: bool,
    },
    ReadingRewind {
        home: String,
        is_first: bool,
    },
}

impl Drop for PiRuntime {
    fn drop(&mut self) {
        self.retry_fork_cleanup();
        if let Some(Fork {
            step: ForkStep::Returning { home, fork },
            ..
        }) = self.fork.take()
        {
            let _ = self.settle_fork(&home, fork, false);
        }
    }
}

impl PiRuntime {
    pub(in crate::runtime) fn begin_fork_at(
        &mut self,
        target: sage_acp_protocol::session_control::ConversationTarget,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.fork.is_some() || self.active_turn.is_some() {
            return Err(AdapterRuntimeError::Operation);
        }
        self.retry_fork_cleanup();
        if self.forks.len() >= MAX_TRACKED_FORKS {
            return Err(AdapterRuntimeError::BatchCount);
        }
        let home = self.home_path().or_operation()?;
        let egress = self.begin_native(NativeRequest::ForkMessages)?;
        let command_id = self.command_id(&egress)?;
        self.fork = Some(Fork {
            step: ForkStep::Selecting { home, target },
            command_id,
        });
        Ok(egress)
    }
    pub(in crate::runtime) fn begin_fork(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.fork.is_some() || self.active_turn.is_some() {
            return Err(AdapterRuntimeError::Operation);
        }
        self.retry_fork_cleanup();
        if self.forks.len() >= MAX_TRACKED_FORKS {
            return Err(AdapterRuntimeError::BatchCount);
        }
        let home = self.home_path().or_operation()?;
        let egress = self.begin_native(NativeRequest::Clone)?;
        let command_id = self.command_id(&egress)?;
        self.fork = Some(Fork {
            step: ForkStep::Cloning { home },
            command_id,
        });
        Ok(egress)
    }

    pub(super) fn home_path(&self) -> Option<String> {
        if let Some(file) = self
            .session_file
            .as_ref()
            .filter(|path| std::path::Path::new(path.as_str()).is_file())
        {
            return Some(file.as_str().to_owned());
        }
        let dir = self.session_dir.as_deref()?;
        let key = self.external_session.as_ref()?;
        session_path(dir, key.as_str(), SESSION_DIR_SCAN_LIMIT)?
            .into_os_string()
            .into_string()
            .ok()
    }

    pub(super) fn is_fork_step(&self, command_id: &str) -> bool {
        self.fork
            .as_ref()
            .is_some_and(|fork| fork.command_id == command_id)
    }

    pub(super) fn fork_reply(
        &mut self,
        command: NativeCommand,
        data: Option<Value>,
        awaited: bool,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        let step = self.fork.as_ref().or_frame()?.step.clone();
        if matches!(
            step,
            ForkStep::SelectingRewind { .. }
                | ForkStep::Rewinding { .. }
                | ForkStep::ReadingRewind { .. }
        ) {
            return self.rewind_reply(step, command, data, awaited);
        }
        let cancelled = data.as_ref().map(|data| data["cancelled"].as_bool());
        let (step, request) = match (step, command) {
            (ForkStep::Selecting { home, target }, NativeCommand::ForkMessages) => {
                let entry = data
                    .as_ref()
                    .and_then(|data| resolve_fork_entry(data, &target))
                    .map(|(entry_id, _)| entry_id);
                let Some(entry_id) = entry else {
                    self.fork = None;
                    return Ok(self.answer_fork(awaited, NativeRpcReply::Rejected));
                };
                (ForkStep::Cloning { home }, NativeRequest::Fork { entry_id })
            }
            (ForkStep::Cloning { home }, NativeCommand::Clone | NativeCommand::Fork) => {
                match cancelled {
                    None | Some(Some(true)) => {
                        self.fork = None;
                        return Ok(self.answer_fork(awaited, NativeRpcReply::Rejected));
                    }
                    Some(Some(false)) => (ForkStep::Reading { home }, NativeRequest::ForkState),
                    Some(None) => return Err(self.lost_fork()),
                }
            }
            (ForkStep::Reading { home }, NativeCommand::ForkState) => {
                let fork = data.as_ref().and_then(fork_key);
                let path = home.clone();
                (
                    ForkStep::Returning { home, fork },
                    NativeRequest::ReturnToSession { path },
                )
            }
            (ForkStep::Returning { home, fork }, NativeCommand::ReturnToSession) => {
                self.commands_discovered = false;
                if cancelled != Some(Some(false)) {
                    return Err(self.lost_fork());
                }
                self.fork = None;
                return Ok(self.settle_fork(&home, fork, awaited));
            }
            _ => return Err(self.lost_fork()),
        };
        self.continue_fork_step(step, request, awaited)
    }

    pub(super) fn continue_fork_step(
        &mut self,
        step: ForkStep,
        request: NativeRequest,
        awaited: bool,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        self.fork.as_mut().or_frame()?.step = step;
        let Ok(egress) = self.begin_one(Operation::Native(request), RequestKind::Native) else {
            return Err(self.lost_fork());
        };
        let Ok(command_id) = self.command_id(&egress) else {
            return Err(self.lost_fork());
        };
        if awaited {
            self.native_pending = Some(command_id.clone());
        }
        self.fork.as_mut().or_frame()?.command_id = command_id;
        Ok(Some(egress))
    }

    fn settle_fork(
        &mut self,
        home: &str,
        fork: Option<String>,
        awaited: bool,
    ) -> Option<AdapterEgress> {
        let home_key = session_file_key(home);
        let fork = fork
            .filter(|fork| Some(fork.as_str()) != home_key)
            .and_then(|fork| ExternalId::new("externalSessionId", fork).ok());
        self.forks.push(ForkCopy {
            key: fork.clone(),
            cleanup_pending: false,
        });
        let Some(fork) = fork else {
            return self.answer_fork(awaited, NativeRpcReply::Rejected);
        };
        if !awaited {
            self.cleanup_fork_copy(self.forks.len() - 1);
            return None;
        }
        self.answer_fork(true, NativeRpcReply::Forked(fork))
    }

    pub(super) fn answer_fork(
        &mut self,
        awaited: bool,
        reply: NativeRpcReply,
    ) -> Option<AdapterEgress> {
        if awaited {
            self.native_rpc_reply = Some(reply);
        }
        None
    }

    pub(super) fn lost_fork(&mut self) -> AdapterRuntimeError {
        if let Some(fork) = self.fork.take() {
            if let ForkStep::Returning { home, fork } = fork.step {
                let _ = self.settle_fork(&home, fork, false);
            } else {
                self.forks.push(ForkCopy {
                    key: None,
                    cleanup_pending: false,
                });
            }
        }
        self.native_pending = None;
        self.poison();
        AdapterRuntimeError::Operation
    }

    pub(super) fn fork_step_dropped(&mut self, command_id: &str) {
        if !self.is_fork_step(command_id) {
            return;
        }
        if matches!(
            self.fork.as_ref().map(|fork| &fork.step),
            Some(
                ForkStep::Cloning { .. }
                    | ForkStep::Selecting { .. }
                    | ForkStep::SelectingRewind { .. }
                    | ForkStep::Rewinding { .. }
            )
        ) {
            self.fork = None;
        } else {
            self.lost_fork();
        }
    }

    pub(in crate::runtime) fn release_fork_copy(
        &mut self,
        fork: &ExternalId,
        committed: bool,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        let index = self
            .forks
            .iter()
            .position(|known| known.key.as_ref() == Some(fork))
            .or_operation()?;
        let released = if committed {
            self.forks.remove(index);
            true
        } else {
            self.cleanup_fork_copy(index)
        };
        self.native_rpc_reply = Some(if released {
            NativeRpcReply::Released
        } else {
            NativeRpcReply::Rejected
        });
        Ok(None)
    }

    pub(super) fn retry_fork_cleanup(&mut self) {
        for index in (0..self.forks.len()).rev() {
            if self.forks[index].cleanup_pending {
                self.cleanup_fork_copy(index);
            }
        }
    }

    fn cleanup_fork_copy(&mut self, index: usize) -> bool {
        let Some(key) = self.forks[index].key.as_ref() else {
            return false;
        };
        if self.remove_copy(key) {
            self.forks.remove(index);
            true
        } else {
            self.forks[index].cleanup_pending = true;
            tracing::warn!("a refused Pi fork's session copy could not be removed");
            false
        }
    }

    #[cfg(not(any(test, feature = "test-support")))]
    fn remove_file(&self, path: &std::path::Path) -> std::io::Result<()> {
        std::fs::remove_file(path)
    }

    #[cfg(any(test, feature = "test-support"))]
    fn remove_file(&self, path: &std::path::Path) -> std::io::Result<()> {
        (self.remove_file_for_test)(path)
    }

    fn remove_copy(&self, fork: &ExternalId) -> bool {
        let Some(dir) = self.session_dir.as_deref() else {
            return false;
        };

        let file = dir.join(format!("{}.jsonl", fork.as_str()));
        match self.remove_file(&file) {
            Ok(()) => true,
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        }
    }
}

fn fork_key(state: &Value) -> Option<String> {
    session_file_key(state.get("sessionFile")?.as_str()?).map(str::to_owned)
}

pub(super) fn resolve_fork_entry(
    data: &Value,
    target: &ConversationTarget,
) -> Option<(String, bool)> {
    use sha2::{Digest, Sha256};
    let messages = data.get("messages")?.as_array()?;
    if messages.len() > 4096 {
        return None;
    }
    if let Some(native) = &target.native_turn_id
        && let Some((index, row)) = messages
            .iter()
            .enumerate()
            .find(|(_, row)| row["entryId"] == native.as_str())
        && let Some(entry) = row
            .get("entryId")
            .and_then(Value::as_str)
            .and_then(|entry| ExternalId::new("entryId", entry).ok())
    {
        return Some((entry.as_str().to_owned(), index == 0));
    }
    let wanted = target.prompt_digest?;
    let is_target = |(_, row): &(usize, &Value)| {
        let text = row["text"].as_str();
        text.is_some_and(|text| Sha256::digest(text.as_bytes()).as_slice() == wanted)
    };
    let counted = messages
        .iter()
        .enumerate()
        .rev()
        .nth(target.following_messages as usize);
    let (index, row) = counted.filter(is_target).or_else(|| {
        let kept = messages
            .iter()
            .enumerate()
            .rev()
            .take(target.following_messages as usize);
        let mut same_text = kept.filter(is_target);
        same_text.next().filter(|_| same_text.next().is_none())
    })?;
    let entry = row.get("entryId")?.as_str()?;
    ExternalId::new("entryId", entry)
        .ok()
        .map(|id| (id.as_str().to_owned(), index == 0))
}
