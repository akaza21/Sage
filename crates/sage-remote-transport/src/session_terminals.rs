//! Open terminals of a session that go on in the next one.

use std::collections::HashMap;

use sage_core::sync::lock;
use sage_host_runtime::backend::TerminalStreamEvent;
use tokio::sync::broadcast;

use crate::session_mux::RemoteHostSession;
use crate::session_reattach::spawn_reattach_active_terminals;

/// The open terminals of a session, by handle, with the last output each one has had.
pub type OpenTerminals = HashMap<u64, (broadcast::Sender<TerminalStreamEvent>, u64)>;

impl RemoteHostSession {
    pub fn release_terminals(&self) -> OpenTerminals {
        let seqs = std::mem::take(&mut *lock(&self.inner.terminal_seqs));
        let terminals = std::mem::take(&mut *lock(&self.inner.terminals));
        let with_seq = |(handle, tx)| (handle, (tx, seqs.get(&handle).copied().unwrap_or(0)));
        terminals.into_iter().map(with_seq).collect()
    }

    pub fn take_over_terminals(&self, terminals: OpenTerminals) {
        for (handle, (tx, seq)) in terminals {
            lock(&self.inner.terminal_seqs).insert(handle, seq);
            lock(&self.inner.terminals).insert(handle, tx);
        }
        let _in_runtime = self.tokio_handle.enter();
        spawn_reattach_active_terminals(&self.inner);
    }

    pub fn forget_terminal(&self, handle: u64) {
        lock(&self.inner.terminals).remove(&handle);
        lock(&self.inner.terminal_seqs).remove(&handle);
    }
}
