use sage_acp_core::NativeRead;
use sage_acp_protocol::contract::RequiredText;

use super::{AdapterError, CodexAdapter, McpListAnswer, RequestKind, push_bounded};
use crate::request::OutgoingRequest;

const LISTED_SESSIONS_MAX: usize = 256;

impl CodexAdapter {
    pub fn child_read_pending(&self) -> bool {
        self.pending_read.is_some()
    }

    pub(crate) fn oversize_recoverable(&self) -> bool {
        self.child_read_pending()
            || self.abandoned(RequestKind::is_native_read) > 0
            || self.fork_pending().is_some()
            || self.skills_read_pending()
            || self.mcp_list_awaited()
    }

    fn read_id(&self) -> Option<u64> {
        self.pending_read.as_ref().map(|(id, _)| *id)
    }

    pub(crate) fn read_scope(&self) -> Option<(u64, &NativeRead)> {
        self.pending_read.as_ref().map(|(id, read)| (*id, read))
    }

    pub fn native_read(
        &mut self,
        id: u64,
        read: &NativeRead,
    ) -> Result<OutgoingRequest, AdapterError> {
        if !self.goal_supported()
            || self.pending_read.is_some()
            || self.abandoned_too_many(RequestKind::is_native_read)
        {
            return Err(AdapterError::CapabilityUnavailable);
        }
        let cursor = read.cursor();
        let request = match read {
            NativeRead::ChildTurns {
                child_thread_id: child,
                parent_thread_id: parent,
                ..
            } => {
                if self.bound_thread_id() != Some(parent.as_str())
                    || !self.is_child_thread(child)
                    || child == parent
                {
                    return Err(AdapterError::IdentityConflict);
                }
                let child = RequiredText::<512>::new("childThreadId", child.clone())?;
                OutgoingRequest::turns_list(id, &child, cursor, false)?
            }
            NativeRead::ImportableSessions { excluded, .. } => {
                self.require_method(|methods| methods.snapshot.native_session_import)?;
                let root = self.native_root.as_ref();
                let root = root.ok_or(AdapterError::CapabilityUnavailable)?;
                OutgoingRequest::session_list(id, root, cursor, excluded)?
            }
            NativeRead::ImportTurns { thread_id, .. } => {
                self.require_method(|methods| methods.snapshot.native_session_import)?;
                if !self.listed_sessions.contains(thread_id) {
                    return Err(AdapterError::IdentityConflict);
                }
                let thread = RequiredText::<512>::new("threadId", thread_id.clone())?;
                OutgoingRequest::turns_list(id, &thread, cursor, true)?
            }
        };
        let request = self.reserve(request)?;
        self.pending_read = Some((id, read.clone()));
        Ok(request)
    }

    pub(crate) fn remember_listed(&mut self, threads: impl IntoIterator<Item = String>) {
        for thread in threads {
            self.listed_sessions.retain(|listed| *listed != thread);
            push_bounded(&mut self.listed_sessions, LISTED_SESSIONS_MAX, thread);
        }
    }

    pub(crate) fn complete_native_read(&mut self, id: u64) -> Result<(), AdapterError> {
        if self.read_id() != Some(id)
            || !(self.pending_kind(id)).is_some_and(RequestKind::is_native_read)
        {
            return Err(AdapterError::ForeignRequest);
        }
        self.pending_read = None;
        self.take_pending(id);
        self.child_read_tombstone = Some(id);
        Ok(())
    }

    pub(crate) fn oversized_child_response(&mut self, id: u64) -> Result<bool, AdapterError> {
        if self.take_mcp_list_answer(id) == Some(McpListAnswer::Awaited) {
            return Ok(true);
        }
        if self.take_abandoned_read(id) {
            return Ok(false);
        }
        if self.read_id() == Some(id) {
            self.complete_native_read(id)?;
            return Ok(true);
        }
        if self.pending_kind(id).is_some() {
            return Err(AdapterError::ForeignRequest);
        }
        Ok(false)
    }

    pub(crate) fn is_child_read_tombstone(&self, id: u64) -> bool {
        self.child_read_tombstone == Some(id)
    }

    pub(crate) fn is_child_read_tombstone_id_active(&self) -> bool {
        self.child_read_tombstone.is_some() || self.abandoned(RequestKind::is_native_read) > 0
    }

    pub(crate) fn abandon_native_read(&mut self) {
        if self.pending_read.take().is_some() {
            self.abandon(RequestKind::is_native_read);
        }
    }

    pub(crate) fn take_abandoned_read(&mut self, id: u64) -> bool {
        self.take_abandoned(id, RequestKind::is_native_read)
    }
}
