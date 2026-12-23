use serde_json::Value;

use super::{AdapterError, CodexAdapter, RequestKind};
use crate::request::OutgoingRequest;
use sage_acp_core::NativeRpcReply;
use sage_acp_protocol::intent::ExternalId;

pub(crate) const MAX_UNRELEASED_FORKS: usize = 8;

pub(crate) const MAX_FORK_RELEASE_ATTEMPTS: u8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ForkState {
    Loaded,
    Wanted(RequestKind),
    Released,
}

#[derive(Clone, Debug, PartialEq)]
struct ForkEntry {
    thread: ExternalId,
    state: ForkState,
    failures: u8,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct PendingRelease {
    id: u64,
    index: usize,
    background: bool,
    kind: RequestKind,
}

pub(crate) struct ForkRelease {
    pub(crate) background: bool,
    pub(crate) archived: bool,
}

fn first_release(delete: bool) -> RequestKind {
    if delete {
        RequestKind::ForkDelete
    } else {
        RequestKind::ForkArchive
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct ForkLedger {
    threads: Vec<ForkEntry>,
    pending_release: Option<PendingRelease>,
}

impl ForkLedger {
    fn contains(&self, thread: &str) -> bool {
        self.threads
            .iter()
            .any(|entry| entry.thread.as_str() == thread)
    }

    fn unreleased(&self) -> usize {
        self.threads
            .iter()
            .filter(|entry| entry.state != ForkState::Released)
            .count()
    }

    fn position_unreleased(&self, thread: &str) -> Option<usize> {
        self.threads
            .iter()
            .position(|entry| entry.thread.as_str() == thread && entry.state != ForkState::Released)
    }

    fn next_wanted(&self, bound: Option<&str>) -> Option<(usize, RequestKind)> {
        self.threads
            .iter()
            .enumerate()
            .find_map(|(index, entry)| match entry.state {
                ForkState::Wanted(kind) if Some(entry.thread.as_str()) != bound => {
                    Some((index, kind))
                }
                _ => None,
            })
    }

    fn remember(&mut self, thread: ExternalId) {
        if self.contains(thread.as_str()) {
            return;
        }
        if self.threads.len() == MAX_UNRELEASED_FORKS
            && let Some(oldest) = self
                .threads
                .iter()
                .position(|entry| entry.state == ForkState::Released)
        {
            self.threads.remove(oldest);
            if let Some(pending) = self.pending_release.as_mut()
                && pending.index > oldest
            {
                pending.index -= 1;
            }
        }
        if self.threads.len() < MAX_UNRELEASED_FORKS {
            self.threads.push(ForkEntry {
                thread,
                state: ForkState::Loaded,
                failures: 0,
            });
        }
    }

    fn release_failed(&mut self, index: usize, kind: RequestKind) {
        let Some(entry) = self.threads.get_mut(index) else {
            return;
        };
        if entry.state == ForkState::Released {
            return;
        }
        entry.failures = entry.failures.saturating_add(1);
        entry.state = if entry.failures >= MAX_FORK_RELEASE_ATTEMPTS {
            ForkState::Released
        } else {
            ForkState::Wanted(kind)
        };
    }

    pub(super) fn release_unwritten(&mut self, id: u64) {
        if let Some(pending) = self.pending_release
            && pending.id == id
        {
            self.pending_release = None;
            self.release_failed(pending.index, pending.kind);
        }
    }
}

impl CodexAdapter {
    pub(crate) fn fork_pending(&self) -> Option<u64> {
        self.pending_fork
    }

    pub(crate) fn is_fork_thread(&self, thread: &str) -> bool {
        self.pending_fork.is_some() || self.forks.contains(thread)
    }

    pub(crate) fn remember_fork(&mut self, thread: ExternalId) {
        self.forks.remember(thread);
    }

    pub(crate) fn fork_rpc_pending(&self) -> bool {
        self.pending_fork.is_some()
            || self
                .forks
                .pending_release
                .is_some_and(|pending| !pending.background)
    }

    pub(crate) fn fork_release_pending(&self) -> Option<(u64, bool)> {
        self.forks
            .pending_release
            .map(|pending| (pending.id, pending.background))
    }

    pub(crate) fn fork_ledger_full(&self) -> bool {
        self.forks.unreleased() >= MAX_UNRELEASED_FORKS
    }

    pub(crate) fn queue_fork_release(&mut self, thread: &str, delete: bool) -> bool {
        if !self
            .forks
            .pending_release
            .is_some_and(|pending| pending.background)
            || self.bound_thread_id() == Some(thread)
        {
            return false;
        }
        let Some(index) = self.forks.position_unreleased(thread) else {
            return false;
        };
        self.forks.threads[index].state = ForkState::Wanted(first_release(delete));
        true
    }

    pub fn release_fork(
        &mut self,
        id: u64,
        thread: &str,
        delete: bool,
    ) -> Result<OutgoingRequest, AdapterError> {
        let index = self
            .forks
            .position_unreleased(thread)
            .ok_or(AdapterError::ForeignRequest)?;
        if self.forks.pending_release.is_some() || self.bound_thread_id() == Some(thread) {
            return Err(AdapterError::ForeignRequest);
        }
        self.request_release(id, index, first_release(delete), false)
    }

    pub fn defer_fork_release(&mut self, thread: &str, delete: bool) -> bool {
        if self.bound_thread_id() == Some(thread) {
            return false;
        }
        let Some(entry) = self
            .forks
            .threads
            .iter_mut()
            .find(|entry| entry.thread.as_str() == thread && entry.state == ForkState::Loaded)
        else {
            return false;
        };
        entry.state = ForkState::Wanted(first_release(delete));
        true
    }

    pub(crate) fn has_deferred_fork_release(&self) -> bool {
        self.forks.pending_release.is_none()
            && self.active_turn_id.is_none()
            && self.forks.next_wanted(self.bound_thread_id()).is_some()
    }

    pub(crate) fn next_deferred_fork_release(
        &mut self,
        id: u64,
    ) -> Result<OutgoingRequest, AdapterError> {
        if !self.has_deferred_fork_release() {
            return Err(AdapterError::ForeignRequest);
        }
        let (index, kind) = self
            .forks
            .next_wanted(self.bound_thread_id())
            .ok_or(AdapterError::ForeignRequest)?;
        self.request_release(id, index, kind, true)
    }

    pub(crate) fn unarchive_fork(
        &mut self,
        id: u64,
        background: bool,
    ) -> Result<OutgoingRequest, AdapterError> {
        let index = self
            .forks
            .threads
            .iter()
            .position(|entry| entry.state == ForkState::Wanted(RequestKind::ForkUnarchive))
            .ok_or(AdapterError::ForeignRequest)?;
        self.request_release(id, index, RequestKind::ForkUnarchive, background)
    }

    fn request_release(
        &mut self,
        id: u64,
        index: usize,
        kind: RequestKind,
        background: bool,
    ) -> Result<OutgoingRequest, AdapterError> {
        let thread = self.forks.threads[index].thread.clone();
        let request = self.reserve(OutgoingRequest::fork_release(id, thread.as_str(), kind)?)?;
        self.forks.threads[index].state = ForkState::Loaded;
        self.forks.pending_release = Some(PendingRelease {
            id,
            index,
            background,
            kind,
        });
        Ok(request)
    }

    pub(crate) fn complete_fork_release(
        &mut self,
        id: u64,
        released: bool,
    ) -> Result<ForkRelease, AdapterError> {
        let Some(PendingRelease {
            id: pending,
            index,
            background,
            kind,
        }) = self.forks.pending_release
        else {
            return Err(AdapterError::ForeignRequest);
        };
        if pending != id || self.pending_kind(id) != Some(kind) {
            return Err(AdapterError::ForeignRequest);
        }
        self.forks.pending_release = None;
        let archived = released && kind == RequestKind::ForkArchive;
        if !released {
            self.forks.release_failed(index, kind);
        } else if let Some(entry) = self.forks.threads.get_mut(index) {
            entry.state = if archived {
                ForkState::Wanted(RequestKind::ForkUnarchive)
            } else {
                ForkState::Released
            };
        }
        let removed = self.take_pending(id);
        debug_assert_eq!(removed, Some(kind));
        Ok(ForkRelease {
            background,
            archived,
        })
    }

    pub fn fork(&mut self, id: u64, before: Option<&str>) -> Result<OutgoingRequest, AdapterError> {
        self.require_method(|methods| methods.snapshot.rewind.fork_at)?;
        if before.is_some_and(|turn| turn.starts_with(super::REJECTED_TURN)) {
            return Err(AdapterError::ForeignRequest);
        }
        if self.pending_fork.is_some()
            || self.pending_read.is_some()
            || self.turn_start_correlations.has_pending()
            || self.active_turn_id.is_some()
            || self.provisional_turn.is_some()
        {
            return Err(AdapterError::TurnAlreadyActive);
        }
        if self.fork_ledger_full() {
            return Err(AdapterError::PendingFull);
        }
        let thread = self
            .external_thread_id
            .clone()
            .ok_or(AdapterError::SessionUnavailable)?;
        let request = self.reserve(OutgoingRequest::fork(
            id,
            &thread,
            self.native_root.as_ref(),
            before,
        )?)?;
        self.pending_fork = Some(id);
        Ok(request)
    }

    pub(crate) fn complete_fork(&mut self, id: u64) -> Result<(), AdapterError> {
        if self.pending_fork != Some(id) || self.pending_kind(id) != Some(RequestKind::Fork) {
            return Err(AdapterError::ForeignRequest);
        }
        self.pending_fork = None;
        let removed = self.take_pending(id);
        debug_assert_eq!(removed, Some(RequestKind::Fork));
        Ok(())
    }

    pub(crate) fn bound_thread_id(&self) -> Option<&str> {
        self.external_thread_id.as_ref().map(|value| value.as_str())
    }
}

pub(crate) fn fork_reply(value: &Value, source: Option<&str>) -> NativeRpcReply {
    if value.get("error").is_some() {
        return NativeRpcReply::Rejected;
    }
    let Some(thread) = value
        .get("result")
        .and_then(|result| result.get("thread"))
        .and_then(Value::as_object)
    else {
        return NativeRpcReply::Rejected;
    };
    let forked_from = thread.get("forkedFromId");
    let lineage_matches = match (forked_from, source) {
        (None | Some(Value::Null), Some(_)) => true,
        (Some(Value::String(from)), Some(source)) => from == source,
        _ => false,
    };
    match thread.get("id").and_then(Value::as_str) {
        Some(id) if lineage_matches && Some(id) != source => {
            ExternalId::new("externalSessionId", id.to_owned())
                .map_or(NativeRpcReply::Rejected, NativeRpcReply::Forked)
        }
        _ => NativeRpcReply::Rejected,
    }
}
