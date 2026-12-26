use serde_json::{Value, json};

use crate::{Request, session_file_key};
use sage_acp_core::{AdapterEgress, AdapterRuntimeError, NativeRpcReply, OrAdapterError};
use sage_acp_protocol::{intent::ExternalId, session_control::ConversationTarget};

use super::super::PiRuntime;
use super::session::{SESSION_DIR_SCAN_LIMIT, session_path};

const MAX_TRACKED_FORKS: usize = 8;

pub(in crate::runtime) struct ForkCopy {
    key: Option<ExternalId>,
    cleanup_pending: bool,
}

#[derive(Debug, Clone)]
pub(in crate::runtime) struct Fork {
    home: String,
    step: ForkStep,
    command_id: String,
}

#[derive(Debug, Clone)]
enum ForkStep {
    Selecting(ConversationTarget),
    Cloning,
    Reading,
    Returning(Option<String>),
}

impl Drop for PiRuntime {
    fn drop(&mut self) {
        self.retry_fork_cleanup();
        if let Some(Fork {
            home,
            step: ForkStep::Returning(fork),
            ..
        }) = self.fork.take()
        {
            self.settle_fork(&home, fork, false);
        }
    }
}

impl PiRuntime {
    pub(in crate::runtime) fn begin_fork(
        &mut self,
        target: Option<ConversationTarget>,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.fork.is_some() || self.active_turn.is_some() {
            return Err(AdapterRuntimeError::Operation);
        }
        self.retry_fork_cleanup();
        if self.forks.len() >= MAX_TRACKED_FORKS {
            return Err(AdapterRuntimeError::BatchCount);
        }
        let home = self.home_path().or_operation()?;
        let (request, step) = match target {
            Some(target) => (Request::ForkMessages, ForkStep::Selecting(target)),
            None => (Request::Clone, ForkStep::Cloning),
        };
        let egress = self.begin_native(request, Value::Null)?;
        let command_id = self.command_id(&egress)?;
        self.fork = Some(Fork {
            home,
            step,
            command_id,
        });
        Ok(egress)
    }

    fn home_path(&self) -> Option<String> {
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
        command: Request,
        data: Option<Value>,
        awaited: bool,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        let Fork { home, step, .. } = self.fork.clone().or_frame()?;
        let cancelled = data.as_ref().map(|data| data["cancelled"].as_bool());
        let (step, request, fields) = match (step, command) {
            (ForkStep::Selecting(target), Request::ForkMessages) => {
                let entry = data.as_ref().and_then(|data| fork_entry(data, &target));
                let Some(entry_id) = entry else {
                    return Ok(self.refuse_fork(awaited));
                };
                (
                    ForkStep::Cloning,
                    Request::Fork,
                    json!({"entryId": entry_id}),
                )
            }
            (ForkStep::Cloning, Request::Clone | Request::Fork) => match cancelled {
                None | Some(Some(true)) => return Ok(self.refuse_fork(awaited)),
                Some(Some(false)) => (ForkStep::Reading, Request::ForkState, Value::Null),
                Some(None) => return Err(self.lost_fork()),
            },
            (ForkStep::Reading, Request::ForkState) => (
                ForkStep::Returning(data.as_ref().and_then(fork_key)),
                Request::ReturnToSession,
                json!({"sessionPath": home}),
            ),
            (ForkStep::Returning(fork), Request::ReturnToSession) => {
                self.commands_discovered = false;
                if cancelled != Some(Some(false)) {
                    return Err(self.lost_fork());
                }
                self.fork = None;
                self.settle_fork(&home, fork, awaited);
                return Ok(None);
            }
            _ => return Err(self.lost_fork()),
        };

        self.fork.as_mut().or_frame()?.step = step;
        let sent = self.send(request, fields);
        let sent = sent.and_then(|egress| Ok((self.command_id(&egress)?, egress)));
        let Ok((command_id, egress)) = sent else {
            return Err(self.lost_fork());
        };
        if awaited {
            self.native_pending = Some(command_id.clone());
        }
        self.fork.as_mut().or_frame()?.command_id = command_id;
        Ok(Some(egress))
    }

    fn refuse_fork(&mut self, awaited: bool) -> Option<AdapterEgress> {
        self.fork = None;
        self.answer_fork(awaited, NativeRpcReply::Rejected);
        None
    }

    fn settle_fork(&mut self, home: &str, fork: Option<String>, awaited: bool) {
        let home_key = session_file_key(home);
        let fork = fork
            .filter(|fork| Some(fork.as_str()) != home_key)
            .and_then(|fork| ExternalId::new("externalSessionId", fork).ok());
        self.forks.push(ForkCopy {
            key: fork.clone(),
            cleanup_pending: false,
        });
        match fork {
            Some(fork) if awaited => self.answer_fork(true, NativeRpcReply::Forked(fork)),
            Some(_) => {
                self.cleanup_fork_copy(self.forks.len() - 1);
            }
            None => self.answer_fork(awaited, NativeRpcReply::Rejected),
        }
    }

    fn answer_fork(&mut self, awaited: bool, reply: NativeRpcReply) {
        if awaited {
            self.native_rpc_reply = Some(reply);
        }
    }

    fn lost_fork(&mut self) -> AdapterRuntimeError {
        if let Some(Fork { home, step, .. }) = self.fork.take() {
            let fork = match step {
                ForkStep::Returning(fork) => fork,
                _ => None,
            };
            self.settle_fork(&home, fork, false);
        }
        self.native_pending = None;
        self.poison();
        AdapterRuntimeError::Operation
    }

    pub(super) fn fork_step_dropped(&mut self, command_id: &str) {
        match &self.fork {
            Some(fork) if fork.command_id != command_id => {}
            Some(Fork {
                step: ForkStep::Cloning | ForkStep::Selecting(_),
                ..
            }) => self.fork = None,
            Some(_) => {
                self.lost_fork();
            }
            None => {}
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

    fn retry_fork_cleanup(&mut self) {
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

fn fork_entry(data: &Value, target: &ConversationTarget) -> Option<String> {
    use sha2::{Digest, Sha256};
    let messages = data.get("messages")?.as_array()?;
    if messages.len() > 4096 {
        return None;
    }
    if let Some(native) = &target.native_turn_id {
        let mut entries = messages.iter().filter_map(|row| row["entryId"].as_str());
        return entries
            .find(|entry| *entry == native.as_str())
            .map(str::to_owned);
    }
    let wanted = target.prompt_digest?;
    let is_target = |row: &&Value| {
        let text = row["text"].as_str();
        text.is_some_and(|text| Sha256::digest(text.as_bytes()).as_slice() == wanted)
    };
    let counted = (messages.iter().rev()).nth(target.following_messages as usize);
    let row = counted.filter(is_target).or_else(|| {
        let kept = messages
            .iter()
            .rev()
            .take(target.following_messages as usize);
        let mut same_text = kept.filter(is_target);
        same_text.next().filter(|_| same_text.next().is_none())
    })?;
    let entry = row.get("entryId")?.as_str()?;
    ExternalId::new("entryId", entry)
        .ok()
        .map(|id| id.as_str().to_owned())
}
