use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, mpsc},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use sage_acp_core::{
    GoalAction, NativeRead, NativeRpcIntent, NativeRpcReply, NativeRpcRequest, Prompt,
    PromptSendError,
};
use sage_acp_protocol::{
    contract::{
        ClientIntentId, EntityRevision, ProjectGeneration, ProjectionRevision, RequiredText,
        RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageServerRequestId,
        SageTurnId,
    },
    lifecycle::{DeliveryState, TurnState},
    permissions::PermissionDecision,
    scheduler::RuntimeOwner,
    session_config::{ConfigId, ConfigIntent, ConfigMutation, ConfigRevision},
    session_control::SessionControl,
};
use sage_acp_store::AdapterTurnCursor;

use super::mailbox::{Envelope, HostMailbox};
use super::types::{HostCommand, HostReply};
use super::*;
use sage_test_support::test_wait::until;

use crate::{
    LiveRuntimePort,
    process_driver::{DriverMailbox, ProcessLivePort},
};

type Slot<T> = Arc<Mutex<Option<T>>>;
type Gate = (mpsc::Sender<()>, mpsc::Receiver<()>);

fn gate() -> (mpsc::Receiver<()>, mpsc::Sender<()>, Gate) {
    let (reached, entered) = mpsc::channel();
    let (release, released) = mpsc::channel();
    (entered, release, (reached, released))
}

#[derive(Default)]
struct FakeEngine {
    events: Arc<Mutex<Vec<&'static str>>>,
    configured: Arc<Mutex<Vec<String>>>,
    writes: VecDeque<PromptWrite>,
    failure: Option<(&'static str, HostError)>,
    prepare_gate: Option<Gate>,
    held_config: Option<Slot<ConfigCompletionSink>>,
    native_rpc: Slot<NativeRpcCompletionSink>,
    steer_port: Option<ProcessLivePort>,
}

impl FakeEngine {
    fn failing(step: &'static str, error: HostError) -> Self {
        Self {
            failure: Some((step, error)),
            ..Self::default()
        }
    }

    fn step(&mut self, name: &'static str) -> Result<(), HostError> {
        self.events.lock().unwrap().push(name);
        match self.failure.take_if(|(step, _)| *step == name) {
            Some((_, error)) => Err(error),
            None => Ok(()),
        }
    }

    fn write(&mut self, name: &'static str) -> Result<PromptWrite, HostError> {
        self.step(name)?;
        let write = self.writes.pop_front();
        Ok(write.unwrap_or_else(|| PromptWrite::Complete(turn())))
    }
}

impl RuntimeEngine for FakeEngine {
    fn begin_native_rpc(
        &mut self,
        _: &NativeRpcIntent,
        _: Instant,
        completion: NativeRpcCompletionSink,
    ) -> Result<(), HostError> {
        self.step("beginNativeRpc")?;
        *self.native_rpc.lock().unwrap() = Some(completion);
        Ok(())
    }

    fn begin_configure_session(
        &mut self,
        intent: &ConfigIntent,
        _: Instant,
        completion: ConfigCompletionSink,
    ) -> Result<(), HostError> {
        self.step("beginConfigureSession")?;
        if let ConfigMutation::Mode(mode) = &intent.mutation {
            let mut configured = self.configured.lock().unwrap();
            configured.push(mode.as_str().to_owned());
        }
        match &self.held_config {
            Some(held) => *held.lock().unwrap() = Some(completion),
            None => completion.complete(Ok(())),
        }
        Ok(())
    }

    fn abandon_configuration(&mut self, _: Instant) {
        let _ = self.step("abandonConfiguration");
    }

    fn resolve_permission(
        &mut self,
        _: &RuntimeOwner,
        _: &SageServerRequestId,
        _: PermissionDecision,
    ) -> Result<(), HostError> {
        self.step("resolvePermission")
    }

    fn activate(&mut self, _: &RuntimeOwner) -> Result<(), HostError> {
        self.step("activate")
    }

    fn prepare_prompt(&mut self, _: &HostPromptIntent) -> Result<SageTurnId, HostError> {
        if let Some((reached, released)) = self.prepare_gate.take() {
            reached.send(()).unwrap();
            let _ = released.recv();
        }
        self.step("preparePrompt")?;
        Ok(turn())
    }

    fn dispatch_prompt(
        &mut self,
        _: &RuntimeOwner,
        _: &SageTurnId,
    ) -> Result<PromptWrite, HostError> {
        self.write("dispatchPrompt")
    }

    fn begin_steer(
        &mut self,
        intent: &HostSteerIntent,
        deadline: Instant,
        completion: SteerCompletionSink,
    ) -> Result<(), HostError> {
        self.step("dispatchSteer")?;
        let port = self.steer_port.as_mut().expect("a worker to steer");
        port.begin_steer(intent, deadline, completion)
    }

    fn retry_prompt(&mut self, _: &RuntimeOwner, _: &SageTurnId) -> Result<PromptWrite, HostError> {
        self.write("retryPrompt")
    }

    fn record_delivery_unknown(
        &mut self,
        _: &RuntimeOwner,
        _: &SageTurnId,
    ) -> Result<(), HostError> {
        self.step("deliveryUnknown")
    }

    fn record_retry_exhausted(
        &mut self,
        _: &RuntimeOwner,
        _: &SageTurnId,
    ) -> Result<(), HostError> {
        self.step("retryExhausted")
    }

    fn begin_cancel(&mut self, _: &HostCancelIntent) -> Result<(), HostError> {
        self.step("beginCancel")
    }

    fn dispatch_cancel(&mut self, _: &HostCancelIntent) -> Result<(), HostError> {
        self.step("dispatchCancel")
    }

    fn accept_terminal(&mut self, _: &AdapterTurnCursor) -> Result<(), HostError> {
        self.step("acceptTerminal")
    }

    fn begin_close(&mut self, _: &HostCloseIntent) -> Result<(), HostError> {
        self.step("beginClose")
    }

    fn converge_zero(&mut self, _: &HostCloseIntent) -> Result<(), HostError> {
        self.step("convergeZero")
    }

    fn finalize_close(&mut self, _: &HostCloseIntent) -> Result<(), HostError> {
        self.step("finalizeClose")
    }

    fn shutdown(&mut self, _: Instant) -> Result<(), HostError> {
        self.step("shutdown")
    }
}

struct Running {
    host: Arc<RuntimeHost>,
    owner: RuntimeOwner,
    events: Arc<Mutex<Vec<&'static str>>>,
}

impl std::ops::Deref for Running {
    type Target = RuntimeHost;

    fn deref(&self) -> &RuntimeHost {
        &self.host
    }
}

impl Running {
    fn start(engine: FakeEngine) -> Self {
        let events = Arc::clone(&engine.events);
        Self::activated(RuntimeHost::start(engine), events)
    }

    fn start_with_timeout(engine: FakeEngine, timeout: Duration) -> Self {
        let events = Arc::clone(&engine.events);
        Self::activated(RuntimeHost::start_with_timeout(engine, timeout), events)
    }

    fn activated(
        host: Result<RuntimeHost, HostError>,
        events: Arc<Mutex<Vec<&'static str>>>,
    ) -> Self {
        let host = Arc::new(host.unwrap());
        let owner = owner("project-a");
        host.without_timeout_override(|| host.activate(owner.clone()))
            .unwrap();
        Self {
            host,
            owner,
            events,
        }
    }

    fn events(&self) -> Vec<&'static str> {
        self.events.lock().unwrap()[1..].to_vec()
    }

    fn wait_for(&self, event: &'static str) {
        until(event, || self.events().contains(&event));
    }

    fn send_prompt(&self) -> Result<HostOutcome, PromptSendError<HostError>> {
        self.host.send(prompt(&self.owner))
    }

    fn end_turn(&self, state: TurnState) -> Result<(), HostError> {
        self.end_turn_as(self.owner.clone(), state)
    }

    fn end_turn_as(&self, owner: RuntimeOwner, state: TurnState) -> Result<(), HostError> {
        let cursor = AdapterTurnCursor::test_only(
            turn(),
            state,
            DeliveryState::Correlated,
            EntityRevision::new(2).unwrap(),
            ProjectionRevision::new(3).unwrap(),
        );
        self.host.try_notify_terminal(owner, cursor)?.wait()
    }

    fn settled_state(&self) -> HostState {
        let state = self.host.without_timeout_override(|| self.host.state());
        state.unwrap()
    }

    fn native_rpc(&self, request: NativeRpcRequest) -> Result<NativeRpcReply, HostError> {
        self.host.native_rpc(NativeRpcIntent {
            owner: self.owner.clone(),
            request,
        })
    }

    fn in_background<T: Send + 'static>(
        &self,
        call: impl FnOnce(&RuntimeHost, &RuntimeOwner) -> T + Send + 'static,
    ) -> JoinHandle<T> {
        let (host, owner) = (Arc::clone(&self.host), self.owner.clone());
        std::thread::spawn(move || call(&host, &owner))
    }
}

fn take<T>(slot: &Slot<T>) -> T {
    until("the engine never began", || slot.lock().unwrap().is_some());
    slot.lock().unwrap().take().unwrap()
}

fn push(
    mailbox: &HostMailbox,
    command: HostCommand,
) -> Result<mpsc::Receiver<Result<HostReply, HostError>>, HostError> {
    let (reply, response) = mpsc::sync_channel(1);
    mailbox.try_push(Envelope {
        command,
        reply,
        deadline: Instant::now() + Duration::from_secs(1),
    })?;
    Ok(response)
}

fn project(value: &str) -> SageProjectId {
    SageProjectId::parse(value).unwrap()
}

fn owner(value: &str) -> RuntimeOwner {
    RuntimeOwner {
        project_id: project(value),
        chat_id: SageChatId::parse("chat-host").unwrap(),
        session_id: SageAgentSessionId::parse("session-host").unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    }
}

fn prompt(owner: &RuntimeOwner) -> HostPromptIntent {
    HostPromptIntent {
        command: sage_acp_store::PrepareTurnCommand {
            project_id: owner.project_id.clone(),
            project_generation: ProjectGeneration::new(1).unwrap(),
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
            runtime_epoch: owner.runtime_epoch,
            expected_projection_revision: ProjectionRevision::ZERO,
            client_intent_id: ClientIntentId::parse("intent-prompt").unwrap(),
            prompt: Prompt::new("prompt", "hello").unwrap(),
            now_millis: sage_core::time::now_millis(),
        },
        access_mode: sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly,
    }
}

fn turn() -> SageTurnId {
    SageTurnId::parse("turn-host").unwrap()
}

fn cancel(owner: &RuntimeOwner) -> HostCancelIntent {
    HostCancelIntent {
        owner: owner.clone(),
        turn_id: turn(),
        client_intent_id: ClientIntentId::parse("intent-cancel").unwrap(),
        now_millis: sage_core::time::now_millis(),
    }
}

fn steer(owner: &RuntimeOwner) -> HostSteerIntent {
    HostSteerIntent {
        owner: owner.clone(),
        turn_id: turn(),
        prompt: Prompt::new("prompt", "Change direction").unwrap(),
        client_message_id: RequiredText::new("client", "steer-host").unwrap(),
    }
}

fn config(owner: &RuntimeOwner, mode: &str) -> ConfigIntent {
    ConfigIntent {
        owner: owner.clone(),
        expected_config_revision: ConfigRevision::first(),
        mutation: ConfigMutation::Mode(ConfigId::new("mode", mode).unwrap()),
    }
}

fn close(owner: &RuntimeOwner) -> HostCloseIntent {
    HostCloseIntent {
        command: sage_acp_store::CloseSessionCommand {
            project_id: owner.project_id.clone(),
            chat_id: owner.chat_id.clone(),
            expected_projection_revision: ProjectionRevision::ZERO,
            client_intent_id: ClientIntentId::parse("intent-close").unwrap(),
            session_id: owner.session_id.clone(),
            runtime_epoch: owner.runtime_epoch,
            now_millis: sage_core::time::now_millis(),
        },
    }
}

#[test]
fn pending_steer_does_not_block_controls_or_admit_a_second_steer() {
    let worker = Arc::new(DriverMailbox::new().unwrap());
    let running = Running::start(FakeEngine {
        steer_port: Some(ProcessLivePort::new(
            owner("project-a"),
            worker,
            Arc::new(|_| {}),
        )),
        ..FakeEngine::default()
    });
    running.send_prompt().unwrap();
    let pending = running.in_background(|host, owner| host.steer(steer(owner)));
    running.wait_for("dispatchSteer");

    let started = Instant::now();
    assert_eq!(running.steer(steer(&running.owner)), Err(HostError::Intent));
    assert_eq!(
        running.resolve_permission(
            running.owner.clone(),
            SageServerRequestId::parse("request-host").unwrap(),
            PermissionDecision::DENY,
        ),
        Ok(HostOutcome::PermissionResolved)
    );
    assert_eq!(
        running.cancel(cancel(&running.owner)),
        Ok(HostOutcome::CancelQueued)
    );
    assert!(started.elapsed() < Duration::from_millis(250));
    assert_eq!(pending.join().unwrap(), Err(HostError::Intent));
}

#[test]
fn a_pending_settings_change_lets_an_answer_and_stop_through() {
    let held = Slot::default();
    let running = Running::start(FakeEngine {
        held_config: Some(Arc::clone(&held)),
        ..FakeEngine::default()
    });
    running.send_prompt().unwrap();
    let configuring =
        running.in_background(|host, owner| host.configure_session(config(owner, "ask")));
    let completion = take(&held);

    running
        .resolve_permission(
            running.owner.clone(),
            SageServerRequestId::parse("request-host").unwrap(),
            PermissionDecision::DENY,
        )
        .unwrap();
    running.cancel(cancel(&running.owner)).unwrap();
    completion.complete(Ok(()));
    assert_eq!(
        configuring.join().unwrap(),
        Ok(HostOutcome::SessionConfigured)
    );
    assert!(running.events().ends_with(&[
        "beginConfigureSession",
        "resolvePermission",
        "beginCancel",
        "dispatchCancel"
    ]));
}

#[test]
fn a_second_settings_change_is_refused_and_a_rejected_one_leaves_the_chat_idle() {
    let held = Slot::default();
    let running = Running::start(FakeEngine {
        held_config: Some(Arc::clone(&held)),
        ..FakeEngine::default()
    });
    let configuring =
        running.in_background(|host, owner| host.configure_session(config(owner, "ask")));
    let completion = take(&held);
    assert_eq!(
        running.configure_session(config(&running.owner, "ask")),
        Err(HostError::State)
    );
    completion.complete(Err(HostError::ConfigMutationRejected));
    assert_eq!(
        configuring.join().unwrap(),
        Err(HostError::ConfigMutationRejected)
    );
    assert_eq!(running.state(), Ok(HostState::Idle));
}

#[test]
fn close_and_shutdown_abandon_a_pending_settings_change_first() {
    for closes in [true, false] {
        let held = Slot::default();
        let running = Running::start(FakeEngine {
            held_config: Some(Arc::clone(&held)),
            ..FakeEngine::default()
        });
        let configuring =
            running.in_background(|host, owner| host.configure_session(config(owner, "ask")));
        let _unanswered = take(&held);
        let next = if closes {
            let closed = running.close(close(&running.owner));
            assert_eq!(closed, Ok(HostOutcome::Closed));
            "beginClose"
        } else {
            running.shutdown(RuntimeHost::close_deadline()).unwrap();
            "shutdown"
        };
        assert_eq!(configuring.join().unwrap(), Err(HostError::Closed));
        assert_eq!(
            running.events()[..3],
            ["beginConfigureSession", "abandonConfiguration", next]
        );
    }
}

#[test]
fn an_idle_park_waits_out_a_native_rpc_and_refuses_one_while_it_runs() {
    let engine = FakeEngine::default();
    let native_rpc = Arc::clone(&engine.native_rpc);
    let running = Running::start(engine);
    let foreign = NativeRpcIntent {
        owner: owner("project-b"),
        request: NativeRpcRequest::ForkSession,
    };
    assert_eq!(running.host.native_rpc(foreign), Err(HostError::Intent));
    let pending = running.in_background(|host, owner| {
        host.native_rpc(NativeRpcIntent {
            owner: owner.clone(),
            request: NativeRpcRequest::ForkSession,
        })
    });
    let completion = take(&native_rpc);
    assert!(!running.controls_settled());
    assert!(running.host.claim_idle_park().is_none());
    completion.complete(Ok(NativeRpcReply::Rejected));
    assert_eq!(pending.join().unwrap(), Ok(NativeRpcReply::Rejected));
    assert!(running.controls_settled());

    let claim = running.host.claim_idle_park();
    let claim = claim.expect("a settled runtime can park");
    assert!(
        running.host.claim_idle_park().is_none(),
        "one park at a time"
    );
    assert_eq!(
        running.native_rpc(NativeRpcRequest::ForkSession),
        Err(HostError::State)
    );
    assert_eq!(
        running.configure_session(config(&running.owner, "ask")),
        Err(HostError::State)
    );
    assert_eq!(running.events(), ["beginNativeRpc"]);
    drop(claim);
    assert!(running.host.claim_idle_park().is_some());
}

#[test]
fn an_unanswered_request_is_abandoned_and_only_a_passive_read_keeps_the_chat_usable() {
    for (request, settled) in [
        (Some(NativeRpcRequest::UsageRead), HostState::Idle),
        (
            Some(NativeRpcRequest::Goal(GoalAction::PauseExisting)),
            HostState::Recovery,
        ),
        (None, HostState::Recovery),
    ] {
        let engine = FakeEngine {
            held_config: Some(Slot::default()),
            ..FakeEngine::default()
        };
        let native_rpc = Arc::clone(&engine.native_rpc);
        let running = Running::start_with_timeout(engine, Duration::from_millis(100));
        let answered = match request {
            Some(request) => running.native_rpc(request).map(|_| ()),
            None => running
                .configure_session(config(&running.owner, "ask"))
                .map(|_| ()),
        };
        assert_eq!(answered, Err(HostError::Deadline));
        running.wait_for("abandonConfiguration");
        if let Some(late) = native_rpc.lock().unwrap().take() {
            late.complete(Ok(NativeRpcReply::UsageRead));
        }
        assert_eq!(running.settled_state(), settled);
    }
}

#[test]
fn a_native_rpc_that_cannot_begin_in_time_recovers_only_when_not_passive() {
    let title = RequiredText::new("sessionTitle", "Renamed").unwrap();
    let name = RequiredText::new("serverName", "linear").unwrap();
    for (request, settled) in [
        (NativeRpcRequest::UsageRead, HostState::Idle),
        (
            NativeRpcRequest::Control(SessionControl::SetTitle { title }),
            HostState::Idle,
        ),
        (
            NativeRpcRequest::Control(SessionControl::ReadMcpServers),
            HostState::Idle,
        ),
        (
            NativeRpcRequest::Control(SessionControl::ReconnectMcpServer { name }),
            HostState::Idle,
        ),
        (
            NativeRpcRequest::Control(SessionControl::ReloadMcpServers),
            HostState::Recovery,
        ),
        (
            NativeRpcRequest::Read(NativeRead::ImportTurns {
                thread_id: "thread-cli".into(),
                cursor: None,
            }),
            HostState::Idle,
        ),
        (
            NativeRpcRequest::Goal(GoalAction::PauseExisting),
            HostState::Recovery,
        ),
    ] {
        let engine = FakeEngine::failing("beginNativeRpc", HostError::Deadline);
        let running = Running::start(engine);
        assert_eq!(running.native_rpc(request), Err(HostError::Deadline));
        assert_eq!(running.state(), Ok(settled));
    }
}

#[test]
fn a_project_switch_leaves_the_turn_running_and_stop_waits_for_its_dispatch() {
    let running = Running::start(FakeEngine::default());
    let prepared = running.prepare_prompt(prompt(&running.owner)).unwrap();
    assert_eq!(
        running.project_switched_until(project("project-b"), RuntimeHost::close_deadline()),
        Ok(HostOutcome::BackgroundTurnContinues)
    );
    assert_eq!(
        running.cancel(cancel(&running.owner)),
        Err(HostError::Intent)
    );
    assert_eq!(
        running.dispatch_prepared(running.owner.clone(), prepared),
        Ok(HostOutcome::PromptAccepted)
    );
    assert_eq!(running.state(), Ok(HostState::Running));
    assert_eq!(
        running.cancel(cancel(&running.owner)),
        Ok(HostOutcome::CancelQueued)
    );
    assert_eq!(
        running.events(),
        [
            "preparePrompt",
            "dispatchPrompt",
            "beginCancel",
            "dispatchCancel"
        ]
    );
}

#[test]
fn post_commit_cancel_begin_failure_retries_only_the_exact_begin_intent() {
    let engine = FakeEngine::failing("beginCancel", HostError::RecoveryRequired);
    let running = Running::start(engine);
    running.send_prompt().unwrap();
    let intent = cancel(&running.owner);

    assert_eq!(
        running.cancel(intent.clone()),
        Err(HostError::RecoveryRequired)
    );
    assert_eq!(running.state(), Ok(HostState::Recovery));
    let foreign = HostCancelIntent {
        client_intent_id: ClientIntentId::parse("intent-cancel-foreign").unwrap(),
        ..intent.clone()
    };
    assert_eq!(running.cancel(foreign), Err(HostError::Intent));
    assert_eq!(running.cancel(intent), Ok(HostOutcome::CancelQueued));
    assert_eq!(running.state(), Ok(HostState::Running));
    assert_eq!(
        running.events()[2..],
        ["beginCancel", "beginCancel", "dispatchCancel"]
    );
}

#[test]
fn a_prompt_that_may_have_been_sent_is_never_sent_again() {
    let other_turn = SageTurnId::parse("turn-other").unwrap();
    let nothing = || PromptWrite::ZeroBytes(turn());
    let possible = || PromptWrite::PossibleBytes(turn());
    let all = [
        "preparePrompt",
        "dispatchPrompt",
        "retryPrompt",
        "retryExhausted",
    ];
    let possibly_sent = ["preparePrompt", "dispatchPrompt", "deliveryUnknown"];
    for (writes, failure, error, events) in [
        (
            vec![],
            Some(("preparePrompt", HostError::RecoveryRequired)),
            HostError::RecoveryRequired,
            &all[..1],
        ),
        (
            vec![],
            Some(("dispatchPrompt", HostError::Unavailable)),
            HostError::Unavailable,
            &all[..2],
        ),
        (
            vec![possible()],
            None,
            HostError::DeliveryUnknown,
            &possibly_sent[..],
        ),
        (
            vec![possible()],
            Some(("deliveryUnknown", HostError::RecoveryRequired)),
            HostError::DeliveryUnknown,
            &possibly_sent[..],
        ),
        (
            vec![nothing()],
            Some(("retryPrompt", HostError::Unavailable)),
            HostError::Unavailable,
            &all[..3],
        ),
        (
            vec![nothing(), PromptWrite::Complete(other_turn)],
            None,
            HostError::Intent,
            &all[..3],
        ),
        (
            vec![nothing(), nothing()],
            None,
            HostError::RetryExhausted,
            &all[..],
        ),
    ] {
        let running = Running::start(FakeEngine {
            writes: writes.into(),
            failure,
            ..FakeEngine::default()
        });
        assert_eq!(running.send_prompt(), Err(PromptSendError::unknown(error)));
        assert_eq!(running.state(), Ok(HostState::Recovery));
        assert!(running.send_prompt().is_err());
        assert_eq!(running.events(), events);
    }
}

#[test]
fn a_prompt_refused_before_it_is_prepared_is_known_not_to_have_started() {
    for error in [
        HostError::Capacity,
        HostError::RepositoryBusy(sage_acp_store::RepositoryPause::ChangingFiles),
        HostError::PromptRefused("This prompt was not started; ask again once it can run."),
    ] {
        let running = Running::start(FakeEngine::failing("preparePrompt", error.clone()));
        assert_eq!(
            running.send_prompt(),
            Err(PromptSendError::not_started(error))
        );
        assert_eq!(running.state(), Ok(HostState::Idle));
        assert_eq!(running.events(), ["preparePrompt"]);
        assert_eq!(running.send_prompt(), Ok(HostOutcome::PromptAccepted));
    }
}

#[test]
fn a_turns_end_is_retried_exactly_and_close_proves_zero_processes_before_it_finalizes() {
    let engine = FakeEngine::failing("acceptTerminal", HostError::RecoveryRequired);
    let running = Running::start(engine);
    running.send_prompt().unwrap();
    assert_eq!(
        running.end_turn(TurnState::Completed),
        Err(HostError::RecoveryRequired)
    );
    assert_eq!(running.state(), Ok(HostState::Recovery));
    assert_eq!(
        running.end_turn_as(owner("project-foreign"), TurnState::Completed),
        Err(HostError::Intent)
    );
    assert_eq!(running.end_turn(TurnState::Completed), Ok(()));
    assert_eq!(running.state(), Ok(HostState::Idle));
    assert_eq!(
        running.close(close(&running.owner)),
        Ok(HostOutcome::Closed)
    );
    assert_eq!(
        running.events()[2..],
        [
            "acceptTerminal",
            "acceptTerminal",
            "beginClose",
            "convergeZero",
            "finalizeClose",
        ]
    );
}

#[test]
fn a_failed_close_keeps_its_exact_intent_and_resumes_at_the_failed_step() {
    for (step, before, after) in [
        (
            "beginClose",
            vec!["beginClose"],
            ["beginClose", "convergeZero", "finalizeClose"].as_slice(),
        ),
        (
            "convergeZero",
            vec!["beginClose", "convergeZero"],
            &["convergeZero", "finalizeClose"],
        ),
    ] {
        let running = Running::start(FakeEngine::failing(step, HostError::RecoveryRequired));
        let intent = close(&running.owner);
        assert_eq!(
            running.close(intent.clone()),
            Err(HostError::RecoveryRequired)
        );
        assert_eq!(running.state(), Ok(HostState::Recovery));
        assert_eq!(
            running.recover_close(close(&owner("project-foreign"))),
            Err(HostError::Intent)
        );
        assert_eq!(running.events(), before);
        assert_eq!(running.recover_close(intent), Ok(HostOutcome::Closed));
        assert_eq!(running.events()[before.len()..], *after);
    }
}

#[test]
fn a_turn_the_harness_started_runs_until_stop_and_its_terminal_return_the_host_to_idle() {
    let running = Running::start(FakeEngine::default());
    let start = |turn_id| running.try_notify_turn_started(running.owner.clone(), turn_id);
    let started = start(turn()).unwrap();
    until("the host answers the start", || started.settled().unwrap());
    assert_eq!(running.state(), Ok(HostState::Running));
    assert!(running.send_prompt().is_err(), "the chat is busy");
    let second = start(SageTurnId::parse("turn-other").unwrap()).unwrap();
    assert_eq!(running.state(), Ok(HostState::Running));
    assert_eq!(second.settled(), Err(HostError::Intent));

    running.cancel(cancel(&running.owner)).unwrap();
    running.end_turn(TurnState::Cancelled).unwrap();
    assert_eq!(running.state(), Ok(HostState::Idle));
    assert_eq!(
        running.events(),
        ["beginCancel", "dispatchCancel", "acceptTerminal"]
    );
}

#[test]
fn a_prompt_in_flight_while_a_harness_turn_opens_is_refused_and_the_turn_runs() {
    let (entered, release, gate) = gate();
    let running = Running::start(FakeEngine {
        prepare_gate: Some(gate),
        ..FakeEngine::failing("preparePrompt", HostError::Intent)
    });
    let prepare = running.in_background(|host, owner| host.prepare_prompt(prompt(owner)));
    entered.recv().unwrap();
    let started = running
        .try_notify_turn_started(running.owner.clone(), turn())
        .unwrap();
    assert!(!started.settled().unwrap(), "the host is still preparing");
    drop(release);

    assert_eq!(prepare.join().unwrap(), Err(HostError::Intent));
    until("the host answers the start", || started.settled().unwrap());
    assert_eq!(running.state(), Ok(HostState::Running));
}

#[test]
fn shutdown_is_a_barrier_after_the_in_flight_call_and_rejects_queued_data() {
    let (entered, release, gate) = gate();
    let running = Running::start(FakeEngine {
        prepare_gate: Some(gate),
        ..FakeEngine::default()
    });
    let mailbox = &running.host.mailbox;
    let prepared = push(mailbox, HostCommand::PreparePrompt(prompt(&running.owner))).unwrap();
    entered.recv().unwrap();
    let data = push(mailbox, HostCommand::ProjectSwitched(project("project-b"))).unwrap();
    let shutdown = push(mailbox, HostCommand::Shutdown).unwrap();
    drop(release);

    assert!(matches!(
        prepared.recv().unwrap(),
        Ok(HostReply::Prepared(_))
    ));
    assert!(matches!(
        shutdown.recv().unwrap(),
        Ok(HostReply::Outcome(HostOutcome::Shutdown))
    ));
    assert!(matches!(data.recv().unwrap(), Err(HostError::Closed)));
    assert_eq!(running.events(), ["preparePrompt", "shutdown"]);
}

#[test]
fn a_full_host_mailbox_refuses_data_but_still_takes_controls() {
    let mailbox = HostMailbox::new().unwrap();
    let switched = || HostCommand::ProjectSwitched(project("project-b"));
    for _ in 0..8 {
        push(&mailbox, switched()).unwrap();
    }
    assert!(matches!(
        push(&mailbox, switched()),
        Err(HostError::Capacity)
    ));
    push(&mailbox, HostCommand::State).unwrap();
}

#[test]
fn nonresponding_actor_returns_at_deadline_and_closes_queued_work() {
    let (_entered, release, gate) = gate();
    let engine = FakeEngine {
        prepare_gate: Some(gate),
        ..FakeEngine::default()
    };
    let running = Running::start_with_timeout(engine, Duration::from_millis(20));
    assert_eq!(
        running.prepare_prompt(prompt(&running.owner)),
        Err(HostError::Deadline)
    );
    assert_eq!(
        running.without_timeout_override(|| running.state()),
        Err(HostError::RecoveryRequired)
    );
    drop(release);
    assert_eq!(running.shutdown(RuntimeHost::close_deadline()), Ok(()));
}

#[test]
fn a_prompt_carrying_the_largest_admitted_images_is_prepared() {
    use sage_acp_core::{ImagePreview, PromptImage, PromptImages};
    use sage_acp_protocol::intent::ImageMediaType;

    let running = Running::start(FakeEngine::default());
    let image = || PromptImage {
        media_type: ImageMediaType::Png,
        bytes: vec![0; sage_core::limits::PROMPT_IMAGE_TOTAL_BYTES / 2],
        preview: ImagePreview::Thumbnail(
            ImageMediaType::Png,
            vec![0; sage_core::limits::IMAGE_PREVIEW_BYTES],
        ),
    };
    let mut intent = prompt(&running.owner);
    intent.command.prompt.images = PromptImages(Arc::new(vec![image(), image()]));
    assert_eq!(running.prepare_prompt(intent), Ok(turn()));
}

#[test]
fn a_change_asked_while_a_turn_runs_waits_for_its_end_and_the_last_pick_wins() {
    let engine = FakeEngine::default();
    let configured = Arc::clone(&engine.configured);
    let running = Running::start(engine);
    running.send_prompt().unwrap();
    let pick = |mode: &str| {
        let picked = running.configure_session_next_turn(config(&running.owner, mode));
        assert_eq!(picked, Ok(HostOutcome::SessionConfigured));
    };
    pick("first");
    pick("second");
    assert!(configured.lock().unwrap().is_empty(), "the turn runs on");
    running.end_turn(TurnState::Completed).unwrap();
    until("the pick is sent", || {
        !configured.lock().unwrap().is_empty()
    });
    assert_eq!(*configured.lock().unwrap(), ["second"]);
    pick("third");
    assert_eq!(*configured.lock().unwrap(), ["second", "third"]);
}
