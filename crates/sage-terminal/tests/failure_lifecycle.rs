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
use sage_acp_protocol::contract::{ProjectGeneration, SageChatId, SageProjectId};
use sage_project::ProjectRootAuthority;
use sage_terminal::{
    MAX_PER_CHAT, TerminalError, TerminalFactory, TerminalOutputBuffer, TerminalProcess,
    TerminalScope, TerminalSessionPort, TerminalSpawnFailure,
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
        _: Option<&str>,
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
        port.create(auth.as_ref(), &scope, 80, 24, None, None)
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
        port.create(auth.as_ref(), &scope, 80, 24, None, None).await,
        Err(TerminalError::Capacity)
    );
    state.fail_terminate.store(false, Ordering::SeqCst);
    port.shutdown().unwrap();
    assert_eq!(state.terminated.load(Ordering::SeqCst), MAX_PER_CHAT);
    assert_eq!(port.active_session_count().unwrap(), 0);

    let (entered, release) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
    *state.spawn_gate.lock().unwrap() = Some((Arc::clone(&entered), Arc::clone(&release)));
    let (p2, a2, s2) = (Arc::clone(&port), Arc::clone(&auth), scope.clone());
    let task = tokio::spawn(async move { p2.create(a2.as_ref(), &s2, 80, 24, None, None).await });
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn close_project_isolates_projects_and_terminate_session_reaps_orphan_spawn() {
    let temp = TestTempDir::new("sage-terminal-project-isolation");
    let chat = SageChatId::new();
    let auth_a = TestAuthority::new(temp.path().to_path_buf(), chat.clone());
    let mut auth_b = TestAuthority::new(temp.path().to_path_buf(), chat.clone());
    auth_b.project = SageProjectId::parse("project-2").unwrap();

    let scope_a = auth_a.scope(None);
    let scope_b = auth_b.scope(None);
    let state = Arc::new(FakeState {
        fail_terminate: AtomicBool::new(false),
        terminated: AtomicUsize::new(0),
        spawn_gate: Mutex::new(None),
    });
    let port = TerminalSessionPort::with_factory(Box::new(FakeFactory(Arc::clone(&state))));

    let created_a = port
        .create(&auth_a, &scope_a, 80, 24, None, None)
        .await
        .unwrap();
    let created_b = port
        .create(&auth_b, &scope_b, 80, 24, None, None)
        .await
        .unwrap();
    assert_eq!(port.active_session_count().unwrap(), 2);

    // Closing Project A leaves Project B running and writable.
    port.close_project(&auth_a.project).unwrap();
    assert_eq!(port.active_session_count().unwrap(), 1);
    assert_eq!(
        port.write_input(&auth_a, &scope_a, created_a.handle, "echo a")
            .await,
        Err(TerminalError::UnknownSession)
    );
    port.write_input(&auth_b, &scope_b, created_b.handle, "echo b")
        .await
        .unwrap();

    // `terminate_session` reaps a session directly even after its project generation bumped.
    auth_b.generation.store(1, Ordering::SeqCst);
    assert_eq!(
        port.close(&auth_b, &scope_b, created_b.handle).await,
        Err(TerminalError::InvalidScope)
    );
    let wrong_scope = TerminalScope {
        generation: ProjectGeneration::new(1).unwrap(),
        ..scope_b.clone()
    };
    assert_eq!(
        port.terminate_session(&wrong_scope, created_b.handle),
        Err(TerminalError::InvalidScope)
    );
    port.terminate_session(&scope_b, created_b.handle).unwrap();
    assert_eq!(port.active_session_count().unwrap(), 0);
    assert_eq!(state.terminated.load(Ordering::SeqCst), 2);
}
