use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc::{Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

mod engine;

use sage_acp_protocol::{contract::ClientIntentId, scheduler::RuntimeOwner};

#[derive(Clone, Copy)]
pub enum OperationFailure {
    Send,
    Cancel,
    CloseEffect,
    Shutdown,
    SignIn,
}

#[derive(Default)]
pub struct OperationTrace {
    pub send: usize,
    pub cancel: usize,
    pub close: usize,
    pub shutdown: usize,
}

pub struct SuccessfulShutdownRecovery(pub u64);

impl sage_acp_runtime::RuntimeShutdownRecovery for SuccessfulShutdownRecovery {
    fn shutdown_recovery_before(
        &self,
        _: Instant,
    ) -> Result<sage_acp_core::ZeroProcessToken, sage_acp_runtime::HostError> {
        Ok(sage_acp_core::ZeroProcessToken::for_test(self.0))
    }
}

pub struct BlockingShutdownRecovery {
    pub entered: SyncSender<()>,
    pub release: Mutex<Receiver<()>>,
    pub epoch: u64,
}

pub struct BlockingCloseRecovery {
    pub attempts: usize,
    pub entered: SyncSender<()>,
    pub release: Mutex<Receiver<()>>,
}

pub struct BlockingPrepareRecovery {
    pub entered: SyncSender<()>,
    pub release: Mutex<Receiver<()>>,
}

impl sage_acp_runtime::RuntimeShutdownRecovery for BlockingShutdownRecovery {
    fn shutdown_recovery_before(
        &self,
        _: Instant,
    ) -> Result<sage_acp_core::ZeroProcessToken, sage_acp_runtime::HostError> {
        self.entered
            .send(())
            .map_err(|_| sage_acp_runtime::HostError::RecoveryRequired)?;
        self.release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(1))
            .map_err(|_| sage_acp_runtime::HostError::RecoveryRequired)?;
        Ok(sage_acp_core::ZeroProcessToken::for_test(self.epoch))
    }
}

pub type TerminalListing = Result<sage_acp_core::NativeRpcReply, sage_acp_runtime::HostError>;

#[derive(Default)]
pub struct TestRuntime {
    pub script: Option<(OperationFailure, Arc<std::sync::Mutex<OperationTrace>>)>,
    pub blocking_close: Option<BlockingCloseRecovery>,
    pub blocking_prepare: Option<BlockingPrepareRecovery>,
    pub pending_steer: Option<Arc<Mutex<Option<sage_acp_runtime::SteerCompletionSink>>>>,
    pub steer_attempts: Option<Arc<AtomicUsize>>,
    pub pending_native: Option<Arc<Mutex<Option<sage_acp_runtime::NativeRpcCompletionSink>>>>,
    pub terminals: Option<Arc<Mutex<TerminalListing>>>,
}

impl TestRuntime {
    pub fn scripted(
        failure: OperationFailure,
        trace: Arc<std::sync::Mutex<OperationTrace>>,
    ) -> Self {
        Self {
            script: Some((failure, trace)),
            blocking_close: None,
            blocking_prepare: None,
            pending_steer: None,
            steer_attempts: None,
            pending_native: None,
            terminals: None,
        }
    }

    pub fn blocking_close(entered: SyncSender<()>, release: Receiver<()>) -> Self {
        Self {
            script: None,
            blocking_close: Some(BlockingCloseRecovery {
                attempts: 0,
                entered,
                release: Mutex::new(release),
            }),
            blocking_prepare: None,
            pending_steer: None,
            steer_attempts: None,
            pending_native: None,
            terminals: None,
        }
    }

    pub fn blocking_prepare(entered: SyncSender<()>, release: Receiver<()>) -> Self {
        Self {
            script: None,
            blocking_close: None,
            blocking_prepare: Some(BlockingPrepareRecovery {
                entered,
                release: Mutex::new(release),
            }),
            pending_steer: None,
            steer_attempts: None,
            pending_native: None,
            terminals: None,
        }
    }
}

pub struct RetryingShutdownRecovery {
    pub attempts: Arc<AtomicUsize>,
    pub epoch: u64,
}

impl sage_acp_runtime::RuntimeShutdownRecovery for RetryingShutdownRecovery {
    fn shutdown_recovery_before(
        &self,
        _: Instant,
    ) -> Result<sage_acp_core::ZeroProcessToken, sage_acp_runtime::HostError> {
        if self.attempts.fetch_add(1, Ordering::AcqRel) == 0 {
            Err(sage_acp_runtime::HostError::RecoveryRequired)
        } else {
            Ok(sage_acp_core::ZeroProcessToken::for_test(self.epoch))
        }
    }
}

pub fn prepare_turn(owner: &RuntimeOwner) -> sage_acp_store::PrepareTurnCommand {
    sage_acp_store::PrepareTurnCommand {
        project_id: owner.project_id.clone(),
        project_generation: sage_acp_protocol::contract::ProjectGeneration::new(1).unwrap(),
        chat_id: owner.chat_id.clone(),
        session_id: owner.session_id.clone(),
        runtime_epoch: owner.runtime_epoch,
        expected_projection_revision: sage_acp_protocol::contract::ProjectionRevision::ZERO,
        client_intent_id: ClientIntentId::new(),
        prompt: crate::transcript_quote::Prompt::new("prompt", "no replay").unwrap(),
        now_millis: sage_core::time::now_millis(),
    }
}
