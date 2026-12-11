//! Black-box failure & concurrency lifecycle contracts using `test-support` fake factory.
//!
//! Contracts locked in:
//! 1. Failed termination retains the session and its capacity slot until a later terminate succeeds.
//! 2. Concurrent `shutdown()` while a spawn is in flight kills the newly spawned shell instead of leaking it.

mod common;

use std::sync::{
    Arc, Barrier, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use common::TestAuthority;
use sage_acp_protocol::contract::SageChatId;
use sage_project::ProjectRootAuthority;
use sage_terminal::{
    MAX_PER_CHAT, TerminalError, TerminalFactory, TerminalOutputBuffer, TerminalProcess,
    TerminalSessionPort, TerminalSpawnFailure,
};
use sage_test_support::temp_dir::TestTempDir;

struct FakeState {
    fail_terminate: AtomicBool,
    terminated: AtomicUsize,
    spawn_gate: Mutex<Option<(Arc<Barrier>, Arc<Barrier>)>>,
}

struct FakeProcess(Arc<FakeState>);
impl TerminalProcess for FakeProcess {
    fn shell_path(&self) -> &str {
        "fake-shell"
    }
    fn write(&mut self, _: &[u8]) -> Result<(), TerminalError> {
        Ok(())
    }
    fn resize(&mut self, _: u16, _: u16) -> Result<(), TerminalError> {
        Ok(())
    }
    fn terminate(&mut self) -> Result<(), TerminalError> {
        if self.0.fail_terminate.load(Ordering::SeqCst) {
            return Err(TerminalError::Backend);
        }
        self.0.terminated.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

struct FakeFactory(Arc<FakeState>);
impl TerminalFactory for FakeFactory {
    fn spawn(
        &self,
        _: &ProjectRootAuthority,
        _: u16,
        _: u16,
        _: TerminalOutputBuffer,
    ) -> Result<Box<dyn TerminalProcess>, TerminalSpawnFailure> {
        if let Some((entered, release)) = self.0.spawn_gate.lock().unwrap().take() {
            entered.wait();
            release.wait();
        }
        Ok(Box::new(FakeProcess(Arc::clone(&self.0))))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_termination_retains_capacity_and_shutdown_during_spawn_kills_shell() {
    let temp = TestTempDir::new("sage-terminal-fail");
    let chat = SageChatId::new();
    let auth = Arc::new(TestAuthority::new(temp.path().to_path_buf(), chat.clone()));
    let scope = auth.scope(Some(chat.clone()));
    let state = Arc::new(FakeState {
        fail_terminate: AtomicBool::new(false),
        terminated: AtomicUsize::new(0),
        spawn_gate: Mutex::new(None),
    });
    let port = Arc::new(TerminalSessionPort::with_factory(Box::new(FakeFactory(
        Arc::clone(&state),
    ))));

    for _ in 0..MAX_PER_CHAT {
        port.create(auth.as_ref(), &scope, 80, 24, None)
            .await
            .unwrap();
    }
    state.fail_terminate.store(true, Ordering::SeqCst);
    assert_eq!(
        port.close_chat(&auth.project, &chat),
        Err(TerminalError::Backend)
    );
    assert_eq!(port.active_session_count().unwrap(), MAX_PER_CHAT);
    assert_eq!(
        port.create(auth.as_ref(), &scope, 80, 24, None).await,
        Err(TerminalError::Capacity)
    );
    state.fail_terminate.store(false, Ordering::SeqCst);
    port.shutdown().unwrap();
    assert_eq!(state.terminated.load(Ordering::SeqCst), MAX_PER_CHAT);
    assert_eq!(port.active_session_count().unwrap(), 0);

    let (entered, release) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
    *state.spawn_gate.lock().unwrap() = Some((Arc::clone(&entered), Arc::clone(&release)));
    let (p2, a2, s2) = (Arc::clone(&port), Arc::clone(&auth), scope.clone());
    let task = tokio::spawn(async move { p2.create(a2.as_ref(), &s2, 80, 24, None).await });
    tokio::task::spawn_blocking(move || entered.wait())
        .await
        .unwrap();
    port.shutdown().unwrap();
    tokio::task::spawn_blocking(move || release.wait())
        .await
        .unwrap();
    assert_eq!(task.await.unwrap(), Err(TerminalError::Ended));
    assert_eq!(state.terminated.load(Ordering::SeqCst), MAX_PER_CHAT + 1);
    assert_eq!(port.active_session_count().unwrap(), 0);
}
