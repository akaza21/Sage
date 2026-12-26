use sage_core::sync::lock;
use std::collections::HashMap;
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use sage_acp_core::{
    FrameWriteOutcome, OutboundFrame, OutboundFrameClass, StdinEndpoint, StdoutEndpoint,
    TreeControl, TreeExit, ZeroProcessToken,
};
use sage_acp_runtime::{
    BoundedThread,
    shared_host::{HostRouter, LeaseSlot, Outbound},
};
use sage_binding_codex as codex;
use sage_binding_codex::CodexScope;
use sage_process::error::LaunchError;

use super::lease::LeasePipes;

const MAX_LEASE_QUEUE: usize = 2048;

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

type EvictFromPool = Box<dyn Fn(&CodexSharedHost) + Send + Sync>;

pub(super) struct CodexSharedHost {
    pub(super) evict: EvictFromPool,
    pub(super) os_control: TreeControl,
    pub(super) stdin: Mutex<Option<StdinEndpoint>>,
    pub(super) inner: Mutex<HostInner>,
    pub(super) cv: Condvar,
    pub(super) reader_thread: Mutex<Option<BoundedThread>>,
    pub(super) watcher_thread: Mutex<Option<BoundedThread>>,
}

pub(super) fn json_line(value: &Value) -> Option<Vec<u8>> {
    let mut bytes = serde_json::to_vec(value).ok()?;
    bytes.push(b'\n');
    Some(bytes)
}

impl CodexSharedHost {
    pub(super) fn spawn(
        evict: EvictFromPool,
        stdin: StdinEndpoint,
        stdout: StdoutEndpoint,
        os_control: TreeControl,
        cleanup_deadline: Instant,
    ) -> Result<Arc<Self>, Option<ZeroProcessToken>> {
        let host = Arc::new(Self {
            evict,
            os_control,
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
        let Ok(mut reader) = BoundedThread::spawn("sage-codex-shared-stdout", move || {
            reader_host.run_reader(stdout);
        }) else {
            return Err(host.abandon(cleanup_deadline));
        };
        let watcher_host = Arc::clone(&host);
        let Ok(watcher) = BoundedThread::spawn("sage-codex-shared-exit", move || {
            let exit = watcher_host
                .os_control
                .observe_root_exit()
                .unwrap_or(TreeExit::ProtocolFailure);
            watcher_host.mark_os_exited(exit);
        }) else {
            lock(&host.inner).dead = true;
            let token = host.abandon(cleanup_deadline);
            let _ = reader.wait(Duration::from_secs(2));
            return Err(token);
        };
        *lock(&host.reader_thread) = Some(reader);
        *lock(&host.watcher_thread) = Some(watcher);
        Ok(host)
    }

    fn abandon(&self, deadline: Instant) -> Option<ZeroProcessToken> {
        self.close_stdin();
        self.os_control
            .terminate_zero_before(TreeExit::ParentShutdown, deadline)
            .ok()
            .map(|(_, token)| token)
    }

    pub(super) fn perform_handshake_and_admit_first(
        self: &Arc<Self>,
        lease_epoch: u64,
        deadline: Instant,
    ) -> Option<(LeasePipes, bool)> {
        let host_req_id = lock(&self.inner).router.host_request_id().ok()?;
        let init_frame = OutboundFrame::new(codex::host_initialize_frame(host_req_id)?).ok()?;
        if matches!(self.write_raw(&init_frame), FrameWriteOutcome::Complete) {
            let unanswered = |inner: &mut HostInner| {
                matches!(inner.handshake, HandshakeState::Pending) && !inner.dead
            };
            let (mut inner, _) = self
                .cv
                .wait_timeout_while(
                    lock(&self.inner),
                    deadline.saturating_duration_since(Instant::now()),
                    unanswered,
                )
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if unanswered(&mut inner) {
                inner.handshake = HandshakeState::Failed;
                drop(inner);
                let _ = self
                    .os_control
                    .request_termination(TreeExit::ParentShutdown);
            }
        } else {
            let mut inner = lock(&self.inner);
            inner.handshake = HandshakeState::Failed;
            inner.dead = true;
        }
        let mut inner = lock(&self.inner);
        if matches!(inner.handshake, HandshakeState::Ready) {
            drop(inner);
            if let Ok(done_frame) = OutboundFrame::new(codex::host_initialized_frame()) {
                let _ = self.write_raw(&done_frame);
            }
            inner = lock(&self.inner);
            if !inner.dead && !inner.tearing_down_os {
                inner.poolable = true;
            }
        }
        let live = !inner.dead
            || matches!(
                inner.handshake,
                HandshakeState::Ready | HandshakeState::Error(_)
            );
        let lease = self.admit(&mut inner, lease_epoch, live)?;
        Some((lease, inner.poolable))
    }

    pub(super) fn try_admit(self: &Arc<Self>, lease_epoch: u64) -> Option<LeasePipes> {
        let mut inner = lock(&self.inner);
        if !inner.poolable || inner.dead || inner.tearing_down_os {
            return None;
        }
        self.admit(&mut inner, lease_epoch, true)
    }

    fn admit(
        self: &Arc<Self>,
        inner: &mut HostInner,
        lease_epoch: u64,
        live: bool,
    ) -> Option<LeasePipes> {
        let slot = inner.router.admit().ok()?;
        let (tx, rx) = mpsc::sync_channel(MAX_LEASE_QUEUE);
        let attached = live.then(|| tx.clone());
        inner.leases.insert(
            slot,
            LeaseChannel {
                tx: attached,
                exited: None,
            },
        );
        let host = Arc::clone(self);
        Some(LeasePipes::new(slot, lease_epoch, host, (tx, rx)))
    }

    pub(super) fn write_lease_frame(
        &self,
        slot: LeaseSlot,
        value: Value,
        class: OutboundFrameClass,
        inbound_tx: &SyncSender<Vec<u8>>,
    ) -> FrameWriteOutcome {
        let outbound = {
            let mut inner = lock(&self.inner);
            let starts = value.get("method").and_then(Value::as_str) == Some("initialize");
            if starts && let HandshakeState::Error(error) = &inner.handshake {
                let refusal = value
                    .get("id")
                    .and_then(|id| json_line(&json!({"id": id, "error": error})));
                inner.handshake = HandshakeState::Failed;
                drop(inner);
                if let Some(refusal) = refusal {
                    let _ = inbound_tx.try_send(refusal);
                }
                return FrameWriteOutcome::Complete;
            }
            if inner.dead {
                return FrameWriteOutcome::ZeroByteFailure;
            }
            inner.router.outbound(slot, value)
        };
        let written = match outbound {
            Ok(Outbound::Write(rewritten)) => serde_json::to_vec(&rewritten)
                .ok()
                .and_then(|bytes| {
                    match class {
                        OutboundFrameClass::Ordinary => OutboundFrame::new(bytes),
                        OutboundFrameClass::Prompt => OutboundFrame::new_prompt(bytes),
                    }
                    .ok()
                })
                .map(|frame| self.write_raw(&frame)),
            Ok(Outbound::Answer(answer)) => json_line(&answer)
                .and_then(|bytes| inbound_tx.try_send(bytes).ok())
                .map(|()| FrameWriteOutcome::Complete),
            Ok(Outbound::Drop) => Some(FrameWriteOutcome::Complete),
            Err(_) => None,
        };
        written.unwrap_or(FrameWriteOutcome::ZeroByteFailure)
    }

    pub(super) fn detach_lease_input(&self, slot: LeaseSlot) {
        if let Some(lease) = lock(&self.inner).leases.get_mut(&slot) {
            lease.tx = None;
        }
    }
}
