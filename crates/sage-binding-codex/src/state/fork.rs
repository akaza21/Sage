use serde_json::Value;

use super::{AdapterError, CodexAdapter, RequestKind};
use crate::request::OutgoingRequest;
use sage_acp_core::{MessageFields, NativeRpcReply};
use sage_acp_protocol::intent::ExternalId;

const MAX_UNRELEASED_FORKS: usize = 8;
const MAX_FORK_RELEASE_ATTEMPTS: u8 = 3;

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

#[derive(Debug, Clone, PartialEq)]
struct PendingRelease {
    id: u64,
    thread: ExternalId,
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
        (self.threads.iter()).any(|entry| entry.thread.as_str() == thread)
    }

    fn unreleased(&self) -> usize {
        (self.threads.iter())
            .filter(|entry| entry.state != ForkState::Released)
            .count()
    }

    fn unreleased_mut(&mut self, thread: &str) -> Option<&mut ForkEntry> {
        (self.threads.iter_mut())
            .find(|entry| entry.thread.as_str() == thread && entry.state != ForkState::Released)
    }

    fn next_wanted(&self, bound: Option<&str>) -> Option<(ExternalId, RequestKind)> {
        (self.threads.iter()).find_map(|entry| match entry.state {
            ForkState::Wanted(kind) if Some(entry.thread.as_str()) != bound => {
                Some((entry.thread.clone(), kind))
            }
            _ => None,
        })
    }

    fn remember(&mut self, thread: ExternalId) {
        if self.contains(thread.as_str()) {
            return;
        }
        let released = |entry: &ForkEntry| entry.state == ForkState::Released;
        if self.threads.len() == MAX_UNRELEASED_FORKS
            && let Some(oldest) = self.threads.iter().position(released)
        {
            self.threads.remove(oldest);
        }
        if self.threads.len() < MAX_UNRELEASED_FORKS {
            self.threads.push(ForkEntry {
                thread,
                state: ForkState::Loaded,
                failures: 0,
            });
        }
    }

    fn release_failed(&mut self, thread: &str, kind: RequestKind) {
        if let Some(entry) = self.unreleased_mut(thread) {
            entry.failures += 1;
            entry.state = if entry.failures >= MAX_FORK_RELEASE_ATTEMPTS {
                ForkState::Released
            } else {
                ForkState::Wanted(kind)
            };
        }
    }

    pub(super) fn release_unwritten(&mut self, id: u64) {
        if let Some(pending) = self.pending_release.take_if(|pending| pending.id == id) {
            self.release_failed(pending.thread.as_str(), pending.kind);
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
        self.pending_fork.is_some() || matches!(self.fork_release_pending(), Some((_, false)))
    }

    pub(crate) fn fork_release_pending(&self) -> Option<(u64, bool)> {
        let pending = self.forks.pending_release.as_ref()?;
        Some((pending.id, pending.background))
    }

    pub(crate) fn fork_ledger_full(&self) -> bool {
        self.forks.unreleased() >= MAX_UNRELEASED_FORKS
    }

    pub(crate) fn queue_fork_release(&mut self, thread: &str, delete: bool) -> bool {
        if !matches!(self.fork_release_pending(), Some((_, true)))
            || self.bound_thread_id() == Some(thread)
        {
            return false;
        }
        self.want_release(thread, delete, |_| true)
    }

    fn want_release(&mut self, thread: &str, delete: bool, allowed: fn(ForkState) -> bool) -> bool {
        let entry = self.forks.unreleased_mut(thread);
        let entry = entry.filter(|entry| allowed(entry.state));
        entry
            .map(|entry| entry.state = ForkState::Wanted(first_release(delete)))
            .is_some()
    }

    pub fn release_fork(
        &mut self,
        id: u64,
        thread: &str,
        delete: bool,
    ) -> Result<OutgoingRequest, AdapterError> {
        if self.forks.unreleased_mut(thread).is_none()
            || self.forks.pending_release.is_some()
            || self.bound_thread_id() == Some(thread)
        {
            return Err(AdapterError::ForeignRequest);
        }
        let thread = ExternalId::new("externalSessionId", thread.to_owned())?;
        self.request_release(id, thread, first_release(delete), false)
    }

    pub fn defer_fork_release(&mut self, thread: &str, delete: bool) -> bool {
        self.bound_thread_id() != Some(thread)
            && self.want_release(thread, delete, |state| state == ForkState::Loaded)
    }

    pub(crate) fn has_deferred_fork_release(&self) -> bool {
        self.forks.pending_release.is_none()
            && self.active_turn.is_none()
            && self.forks.next_wanted(self.bound_thread_id()).is_some()
    }

    pub(crate) fn next_deferred_fork_release(
        &mut self,
        id: u64,
    ) -> Result<OutgoingRequest, AdapterError> {
        let wanted = self.forks.next_wanted(self.bound_thread_id());
        let wanted = wanted.filter(|_| self.has_deferred_fork_release());
        let (thread, kind) = wanted.ok_or(AdapterError::ForeignRequest)?;
        self.request_release(id, thread, kind, true)
    }

    pub(crate) fn unarchive_fork(
        &mut self,
        id: u64,
        background: bool,
    ) -> Result<OutgoingRequest, AdapterError> {
        let archived = ForkState::Wanted(RequestKind::ForkUnarchive);
        let entry = self
            .forks
            .threads
            .iter()
            .find(|entry| entry.state == archived);
        let thread = entry.ok_or(AdapterError::ForeignRequest)?.thread.clone();
        self.request_release(id, thread, RequestKind::ForkUnarchive, background)
    }

    fn request_release(
        &mut self,
        id: u64,
        thread: ExternalId,
        kind: RequestKind,
        background: bool,
    ) -> Result<OutgoingRequest, AdapterError> {
        let request = self.reserve(OutgoingRequest::fork_release(id, thread.as_str(), kind)?)?;
        if let Some(entry) = self.forks.unreleased_mut(thread.as_str()) {
            entry.state = ForkState::Loaded;
        }
        self.forks.pending_release = Some(PendingRelease {
            id,
            thread,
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
        let pending = self.pending_kind(id);
        let release = (self.forks.pending_release)
            .take_if(|release| release.id == id && pending == Some(release.kind))
            .ok_or(AdapterError::ForeignRequest)?;
        let archived = released && release.kind == RequestKind::ForkArchive;
        if !released {
            (self.forks).release_failed(release.thread.as_str(), release.kind);
        } else if let Some(entry) = self.forks.unreleased_mut(release.thread.as_str()) {
            entry.state = if archived {
                ForkState::Wanted(RequestKind::ForkUnarchive)
            } else {
                ForkState::Released
            };
        }
        self.take_pending(id);
        Ok(ForkRelease {
            background: release.background,
            archived,
        })
    }

    pub fn fork(&mut self, id: u64, before: Option<&str>) -> Result<OutgoingRequest, AdapterError> {
        self.require_method(|methods| methods.snapshot.rewind.fork_at)?;
        if before.is_some_and(|turn| turn.starts_with(super::REJECTED_TURN)) {
            return Err(AdapterError::ForeignRequest);
        }
        if self.pending_fork.is_some() || self.pending_read.is_some() || self.turn_in_progress() {
            return Err(AdapterError::TurnAlreadyActive);
        }
        if self.fork_ledger_full() {
            return Err(AdapterError::PendingFull);
        }
        let thread = self.thread()?;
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
        self.take_pending(id);
        Ok(())
    }
}

pub(crate) fn fork_reply(value: &Value, source: Option<&str>) -> NativeRpcReply {
    let forked = || {
        let thread = value.get("result")?.get("thread")?.as_object()?;
        let same_source = match thread.get("forkedFromId") {
            None | Some(Value::Null) => source.is_some(),
            Some(from) => source.is_some() && from.as_str() == source,
        };
        let id = thread
            .text("id")
            .filter(|id| same_source && Some(*id) != source)?;
        ExternalId::new("externalSessionId", id.to_owned()).ok()
    };
    let forked = value.get("error").is_none().then(forked).flatten();
    forked.map_or(NativeRpcReply::Rejected, NativeRpcReply::Forked)
}
