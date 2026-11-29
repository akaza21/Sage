use std::collections::HashMap;
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::acp::{
    bindings::codex::{self, CodexScope},
    process::{StdinEndpoint, StdoutEndpoint, TreeControl, TreeExit, ZeroProcessToken},
    runtime::{
        BoundedThread,
        shared_host::{HostRouter, LeaseSlot, Outbound},
    },
    transport::{FrameWriteOutcome, OutboundFrame, OutboundFrameClass},
};
use sage_process::error::LaunchError;

use super::lease::{LeasePipes, SharedCodexControl, SharedCodexStdin, SharedCodexStdout};
use super::pool::{CodexSharedHostPool, SharedHostKey};

const MAX_LEASE_QUEUE: usize = 256;

pub(super) struct LeaseChannel {
    pub(super) tx: Option<SyncSender<Vec<u8>>>,
    pub(super) exited: Option<TreeExit>,
}

#[derive(Default)]
pub(super) enum HandshakeState {
    #[default]
    Pending,
    Ready,
    Error(Value),
    Failed,
}

pub(super) struct HostInner {
    pub(super) router: HostRouter<CodexScope>,
    pub(super) leases: HashMap<LeaseSlot, LeaseChannel>,
    pub(super) handshake: HandshakeState,
    pub(super) poolable: bool,
    pub(super) dead: bool,
    pub(super) tearing_down_os: bool,
    pub(super) os_exit: Option<TreeExit>,
    pub(super) os_zero_claimed: bool,
    pub(super) os_zero_result: Option<Result<TreeExit, LaunchError>>,
}

/// Manages one OS `codex app-server` child shared across compatible leases.
pub(super) struct CodexSharedHost {
    pub(super) host_id: u64,
    pub(super) key: SharedHostKey,
    pub(super) pool: Weak<CodexSharedHostPool>,
    pub(super) os_control: TreeControl,
    pub(super) stdin: Mutex<Option<StdinEndpoint>>,
    pub(super) inner: Mutex<HostInner>,
    pub(super) cv: Condvar,
    pub(super) reader_thread: Mutex<Option<BoundedThread>>,
    pub(super) watcher_thread: Mutex<Option<BoundedThread>>,
}

impl CodexSharedHost {
    pub(super) fn spawn(
        host_id: u64,
        key: SharedHostKey,
        pool: Weak<CodexSharedHostPool>,
        stdin: StdinEndpoint,
        stdout: StdoutEndpoint,
        os_control: TreeControl,
        cleanup_deadline: Instant,
    ) -> Result<Arc<Self>, Option<ZeroProcessToken>> {
        let host = Arc::new(Self {
            host_id,
            key,
            pool,
            os_control: os_control.clone(),
            stdin: Mutex::new(Some(stdin)),
            inner: Mutex::new(HostInner {
                router: HostRouter::new(CodexScope),
                leases: HashMap::new(),
                handshake: HandshakeState::Pending,
                poolable: false,
                dead: false,
                tearing_down_os: false,
                os_exit: None,
                os_zero_claimed: false,
                os_zero_result: None,
            }),
            cv: Condvar::new(),
            reader_thread: Mutex::new(None),
            watcher_thread: Mutex::new(None),
        });
        let reader_host = Arc::clone(&host);
        let Ok(reader) = BoundedThread::spawn("sage-codex-shared-stdout", move || {
            reader_host.run_reader(stdout);
        }) else {
            host.close_stdin();
            let token = os_control
                .terminate_zero_before(TreeExit::ParentShutdown, cleanup_deadline)
                .ok()
                .map(|(_, token)| token);
            return Err(token);
        };
        let watcher_host = Arc::clone(&host);
        let Ok(watcher) = BoundedThread::spawn("sage-codex-shared-exit", move || {
            let exit = watcher_host
                .os_control
                .observe_root_exit()
                .unwrap_or(TreeExit::ProtocolFailure);
            watcher_host.mark_os_exited(exit);
        }) else {
            host.inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .dead = true;
            host.close_stdin();
            let token = os_control
                .terminate_zero_before(TreeExit::ParentShutdown, cleanup_deadline)
                .ok()
                .map(|(_, token)| token);
            let mut reader = reader;
            let _ = reader.wait(Duration::from_secs(2));
            return Err(token);
        };
        *host
            .reader_thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(reader);
        *host
            .watcher_thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(watcher);
        Ok(host)
    }

    pub(super) fn id(&self) -> u64 {
        self.host_id
    }

    pub(super) fn os_control(&self) -> &TreeControl {
        &self.os_control
    }

    /// Runs the single OS `initialize` + `initialized` handshake cleanly before
    /// allowing concurrent sessions onto this host.
    pub(super) fn perform_handshake_and_admit_first(
        self: &Arc<Self>,
        lease_epoch: u64,
        deadline: Instant,
    ) -> Option<(LeasePipes, bool)> {
        let host_req_id = {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.router.host_request_id().ok()?
        };
        let init_bytes = codex::host_initialize_frame(host_req_id).ok()?;
        let init_frame = OutboundFrame::new(init_bytes).ok()?;
        if !matches!(self.write_raw(&init_frame), FrameWriteOutcome::Complete) {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.handshake = HandshakeState::Failed;
            inner.dead = true;
        } else {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            while matches!(inner.handshake, HandshakeState::Pending) && !inner.dead {
                let now = Instant::now();
                if now >= deadline {
                    inner.handshake = HandshakeState::Failed;
                    drop(inner);
                    let _ = self
                        .os_control
                        .request_termination(TreeExit::ParentShutdown);
                    break;
                }
                let (guard, wait) = self
                    .cv
                    .wait_timeout(inner, deadline.saturating_duration_since(now))
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                inner = guard;
                if wait.timed_out() && matches!(inner.handshake, HandshakeState::Pending) {
                    inner.handshake = HandshakeState::Failed;
                    drop(inner);
                    let _ = self
                        .os_control
                        .request_termination(TreeExit::ParentShutdown);
                    break;
                }
            }
        }
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if matches!(inner.handshake, HandshakeState::Ready) {
            drop(inner);
            if let Ok(done_bytes) = codex::host_initialized_frame()
                && let Ok(done_frame) = OutboundFrame::new(done_bytes)
            {
                let _ = self.write_raw(&done_frame);
            }
            inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !inner.dead && !inner.tearing_down_os {
                inner.poolable = true;
            }
        }
        let slot = inner.router.admit().ok()?;
        let (tx, rx) = mpsc::sync_channel(MAX_LEASE_QUEUE);
        let live_tx = if inner.dead
            && matches!(
                inner.handshake,
                HandshakeState::Failed | HandshakeState::Pending
            ) {
            None
        } else {
            Some(tx.clone())
        };
        inner.leases.insert(
            slot,
            LeaseChannel {
                tx: live_tx,
                exited: None,
            },
        );
        let poolable = inner.poolable;
        drop(inner);
        Some((
            LeasePipes {
                stdin: SharedCodexStdin::new(slot, Arc::clone(self), tx),
                stdout: SharedCodexStdout::new(rx),
                control: SharedCodexControl::new(slot, lease_epoch, Arc::clone(self)),
            },
            poolable,
        ))
    }

    pub(super) fn try_admit(self: &Arc<Self>, lease_epoch: u64) -> Option<LeasePipes> {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !inner.poolable || inner.dead || inner.tearing_down_os {
            return None;
        }
        let slot = inner.router.admit().ok()?;
        let (tx, rx) = mpsc::sync_channel(MAX_LEASE_QUEUE);
        inner.leases.insert(
            slot,
            LeaseChannel {
                tx: Some(tx.clone()),
                exited: None,
            },
        );
        drop(inner);
        Some(LeasePipes {
            stdin: SharedCodexStdin::new(slot, Arc::clone(self), tx),
            stdout: SharedCodexStdout::new(rx),
            control: SharedCodexControl::new(slot, lease_epoch, Arc::clone(self)),
        })
    }

    pub(super) fn write_lease_frame(
        &self,
        slot: LeaseSlot,
        value: Value,
        class: OutboundFrameClass,
        inbound_tx: &SyncSender<Vec<u8>>,
    ) -> FrameWriteOutcome {
        let is_init = value.get("method").and_then(Value::as_str) == Some("initialize");
        let req_id = value.get("id").cloned();
        let outbound = {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if is_init && let HandshakeState::Error(err) = &inner.handshake {
                let err_val = err.clone();
                inner.handshake = HandshakeState::Failed;
                drop(inner);
                if let Some(id) = req_id
                    && let Ok(mut bytes) = serde_json::to_vec(&json!({"id": id, "error": err_val}))
                {
                    bytes.push(b'\n');
                    let _ = inbound_tx.try_send(bytes);
                }
                return FrameWriteOutcome::Complete;
            }
            if inner.dead {
                return FrameWriteOutcome::ZeroByteFailure;
            }
            inner.router.outbound(slot, value)
        };
        match outbound {
            Ok(Outbound::Write(rewritten)) => {
                let Ok(bytes) = serde_json::to_vec(&rewritten) else {
                    return FrameWriteOutcome::ZeroByteFailure;
                };
                let framed = match class {
                    OutboundFrameClass::Ordinary => OutboundFrame::new(bytes),
                    OutboundFrameClass::Prompt => OutboundFrame::new_prompt(bytes),
                };
                let Ok(frame) = framed else {
                    return FrameWriteOutcome::ZeroByteFailure;
                };
                self.write_raw(&frame)
            }
            Ok(Outbound::Answer(answer)) => {
                let Ok(mut bytes) = serde_json::to_vec(&answer) else {
                    return FrameWriteOutcome::ZeroByteFailure;
                };
                bytes.push(b'\n');
                if inbound_tx.try_send(bytes).is_ok() {
                    FrameWriteOutcome::Complete
                } else {
                    FrameWriteOutcome::ZeroByteFailure
                }
            }
            Ok(Outbound::Drop) => FrameWriteOutcome::Complete,
            Err(_) => FrameWriteOutcome::ZeroByteFailure,
        }
    }

    pub(super) fn detach_lease_input(&self, slot: LeaseSlot) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(lease) = inner.leases.get_mut(&slot) {
            lease.tx = None;
        }
    }
}
