use std::{
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use std::sync::Arc;

use super::super::types::{
    ActivationAbortIntent, LiveHostRecovery, LiveHostRecoveryPhase, PendingCodexRecovery,
};
use super::*;
use crate::service::{AcpService, CodexSessionError};
use crate::test_support::ProjectCreateStore;
use crate::test_support::WorkbenchStore;
use crate::test_support::runtime::*;
use sage_acp_protocol::{
    contract::{ClientIntentId, RuntimeEpoch, SageChatId, SageProjectId},
    intent::BindingId,
};
use sage_acp_runtime::{
    CoordinatorActivationJournal, DriverMailbox, LiveRunnerHandle, RuntimeHost,
};
use sage_acp_store::store::{ActivateSessionCommand, StartSessionCommand};

#[test]
fn shutdown_failure_reinserts_exact_recovery_and_retry_releases_capacity() {
    crate::test_support::block_on(async {
        let (service, owner, lease) = activating_session_fixture("recovery-test").await;
        let turn = lease.reserve_turn_for_test().unwrap();
        service
            .lane_at(0)
            .retain_codex_recovery(PendingCodexRecovery::Abort {
                abort: ActivationAbortIntent {
                    owner: owner.clone(),
                    binding_digest: "11".repeat(32),
                    artifact_digest: "22".repeat(32),
                },
                category: ActivationAbortCategory::AssemblyFailure,
                lease,
                proof: ZeroProcessProof::confirmed(owner),
            });

        assert!(
            service
                .shutdown_codex_recovery(Instant::now() + Duration::from_secs(1))
                .is_err()
        );
        assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_some());
        assert!(service.lane_at(0).scheduler.active().is_some());

        turn.abort_before_durable_commit().unwrap();
        assert!(
            service
                .shutdown_codex_recovery(Instant::now() + Duration::from_secs(1))
                .unwrap()
        );
        assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_none());
        assert!(service.lane_at(0).scheduler.active().is_none());
        service.shutdown_blocking().unwrap();
    });
}

#[test]
fn retained_activation_recovery_releases_capacity_before_another_live_admission() {
    crate::test_support::block_on(async {
        let (service, owner, lease) = activating_session_fixture("activation-reclaim").await;
        service
            .lane_at(0)
            .runtime
            .reserve_start(owner.clone())
            .unwrap();
        service.lane_at(0).runtime.mark_recovery(&owner).unwrap();
        service
            .lane_at(0)
            .retain_codex_recovery(PendingCodexRecovery::Abort {
                abort: ActivationAbortIntent {
                    owner: owner.clone(),
                    binding_digest: "11".repeat(32),
                    artifact_digest: "22".repeat(32),
                },
                category: ActivationAbortCategory::AssemblyFailure,
                lease,
                proof: ZeroProcessProof::confirmed(owner.clone()),
            });

        assert!(
            service
                .reclaim_zero_process_capacity(Instant::now() + Duration::from_secs(1))
                .unwrap()
        );
        assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_none());
        let next = RuntimeOwner {
            runtime_epoch: RuntimeEpoch::new(owner.runtime_epoch.get() + 1).unwrap(),
            ..owner
        };
        service
            .lane_at(0)
            .runtime
            .reserve_start(next.clone())
            .unwrap();
        service.lane_at(0).runtime.abandon_start(&next).unwrap();
        service.shutdown_blocking().unwrap();
    });
}

#[test]
fn releasing_the_chat_completes_a_retained_start_and_leaves_it_sendable() {
    crate::test_support::block_on(async {
        let (service, owner, lease) = activating_session_fixture("start-recovery").await;
        let lane = service.lane_at(0);
        lane.runtime.reserve_start(owner.clone()).unwrap();
        lane.runtime.mark_recovery(&owner).unwrap();
        lane.retain_codex_recovery(PendingCodexRecovery::Abort {
            abort: ActivationAbortIntent {
                owner: owner.clone(),
                binding_digest: "11".repeat(32),
                artifact_digest: "22".repeat(32),
            },
            category: ActivationAbortCategory::LaunchFailure,
            lease,
            proof: ZeroProcessProof::confirmed(owner.clone()),
        });
        let stuck = |service: &AcpService| {
            service
                .load_chat_page(owner.project_id.clone(), owner.chat_id.clone(), None)
                .unwrap()
                .sessions
                .as_slice()
                .iter()
                .find(|session| session.id == owner.session_id)
                .unwrap()
                .clone()
        };
        assert_eq!(stuck(&service).next_runtime_epoch, None);
        assert!(service.chat_holds_recovery(&owner.project_id, &owner.chat_id));

        service
            .release_chat_runtime_until(
                &owner.project_id,
                &owner.chat_id,
                Instant::now() + Duration::from_secs(5),
                || true,
            )
            .await
            .unwrap();

        assert!(lane.codex_recovery.lock().unwrap().is_none());
        assert!(!service.chat_holds_recovery(&owner.project_id, &owner.chat_id));
        let session = stuck(&service);
        assert_eq!(
            session.state,
            sage_acp_protocol::lifecycle::SessionState::Created
        );
        assert_eq!(
            session.next_runtime_epoch,
            Some(RuntimeEpoch::new(owner.runtime_epoch.get() + 1).unwrap())
        );
        service.shutdown_blocking().unwrap();
    });
}

async fn activating_session_fixture(
    label: &str,
) -> (AcpService, RuntimeOwner, sage_acp_runtime::SessionTreeLease) {
    let database = crate::test_support::open_database(std::path::Path::new(":memory:")).unwrap();
    let root = std::env::current_dir().unwrap().canonicalize().unwrap();
    let project = database.create_project_with_chat(&root).unwrap();
    let bootstrap = database.bootstrap_snapshot().unwrap();
    let project_id = SageProjectId::parse(project.id).unwrap();
    let chat_id = SageChatId::parse(bootstrap.active_tab_id.unwrap()).unwrap();
    let service = AcpService::new(database).unwrap();
    let revision = service
        .load_chat_page(project_id.clone(), chat_id.clone(), None)
        .unwrap()
        .projection_revision;
    let started = service
        .lane_at(0)
        .sessions
        .start_session(StartSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            expected_projection_revision: revision,
            client_intent_id: ClientIntentId::new(),
            binding_id: BindingId::new("bindingId", label).unwrap(),
            binding_digest: "11".repeat(32),
            harness_version: None,
            model_id: None,
            now_millis: sage_core::time::now_millis(),
        })
        .await
        .unwrap();
    let owner = RuntimeOwner {
        project_id: project_id.clone(),
        chat_id: chat_id.clone(),
        session_id: started.session_id.clone(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    };
    let lease = service
        .lane_at(0)
        .sessions
        .activate_session(ActivateSessionCommand {
            project_id,
            chat_id,
            expected_projection_revision: started.projection_revision,
            client_intent_id: ClientIntentId::new(),
            session_id: started.session_id,
            runtime_epoch: owner.runtime_epoch,
            artifact_digest: "22".repeat(32),
            now_millis: sage_core::time::now_millis(),
        })
        .await
        .unwrap();
    (service, owner, lease)
}

#[test]
fn cancel_after_runner_failure_recovers_durable_runtime_then_releases_slot() {
    crate::test_support::block_on(async {
        let (service, owner) = ready_runtime_fixture("observer").await;

        let running = sage_acp_core::process::launch_fixture_for_test(owner.runtime_epoch.get());
        let (_, _, control) = running.into_parts();
        let runner = LiveRunnerHandle::new(Arc::new(DriverMailbox::new().unwrap()), control);
        let host = Arc::new(sage_acp_runtime::RuntimeHost::start(TestRuntime::default()).unwrap());
        host.activate(owner.clone()).unwrap();
        service.install_runtime_for_test(owner.clone(), host);
        let prepared = service.codex_gate.prepare_live().unwrap();
        let active = service.codex_gate.begin(&prepared).unwrap();
        super::super::observe_runner_failure_for_test(
            &service.lane_at(0).runtime,
            &owner,
            &runner,
            &service.lane_at(0).codex_recovery,
            Arc::new(std::sync::Mutex::new(Some(active))),
        );

        assert!(matches!(
            service.lane_at(0).runtime.for_owner(&owner),
            Err(super::super::super::runtime_slot::RuntimeSlotError::Recovery)
        ));
        assert!(service.lane_at(0).scheduler.active().is_some());
        assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_some());
        assert!(matches!(
            service.cancel_codex_turn(sage_acp_runtime::HostCancelIntent {
                owner: owner.clone(),
                turn_id: sage_acp_protocol::contract::SageTurnId::parse("turn-runner-recovery")
                    .unwrap(),
                client_intent_id: ClientIntentId::new(),
                now_millis: sage_core::time::now_millis(),
            }),
            Err(CodexSessionError::Recovery)
        ));
        assert!(service.lane_at(0).scheduler.active().is_none());
        assert!(matches!(
            service.lane_at(0).runtime.for_owner(&owner),
            Err(super::super::super::runtime_slot::RuntimeSlotError::Foreign)
        ));
        let page = service
            .load_chat_page(owner.project_id, owner.chat_id, None)
            .unwrap();
        let session = page
            .sessions
            .as_slice()
            .iter()
            .find(|session| session.id == owner.session_id)
            .unwrap();
        assert_eq!(
            session.state,
            sage_acp_protocol::lifecycle::SessionState::Failed
        );
        assert_eq!(
            session.residency,
            sage_acp_protocol::lifecycle::Residency::Cold
        );
        service.shutdown_blocking().unwrap();
    });
}

#[test]
fn zero_process_runner_failure_is_reclaimed_before_another_live_admission() {
    crate::test_support::block_on(async {
        let (service, owner) = ready_runtime_fixture("zero-process-reclaim").await;
        let running = sage_acp_core::process::launch_fixture_for_test(owner.runtime_epoch.get());
        let (_, _, control) = running.into_parts();
        control
            .terminate_zero(sage_acp_core::process::TreeExit::ProtocolFailure)
            .expect("fixture tree reaches zero");
        let runner = LiveRunnerHandle::new(Arc::new(DriverMailbox::new().unwrap()), control);
        let host = Arc::new(sage_acp_runtime::RuntimeHost::start(TestRuntime::default()).unwrap());
        host.activate(owner.clone()).unwrap();
        service.install_runtime_for_test(owner.clone(), host);
        let prepared = service.codex_gate.prepare_live().unwrap();
        let active = service.codex_gate.begin(&prepared).unwrap();
        super::super::observe_runner_failure_for_test(
            &service.lane_at(0).runtime,
            &owner,
            &runner,
            &service.lane_at(0).codex_recovery,
            Arc::new(std::sync::Mutex::new(Some(active))),
        );

        assert!(
            service
                .lane_at(0)
                .reclaim_zero_process_runner_capacity(Instant::now() + Duration::from_secs(1))
                .unwrap()
        );
        assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_none());
        assert!(service.lane_at(0).scheduler.active().is_none());
        assert!(matches!(
            service.lane_at(0).runtime.for_owner(&owner),
            Err(super::super::super::runtime_slot::RuntimeSlotError::Foreign)
        ));
        service.shutdown_blocking().unwrap();
    });
}

#[test]
fn live_process_runner_failure_remains_capacity_blocked() {
    crate::test_support::block_on(async {
        let (service, owner) = ready_runtime_fixture("live-process-retain").await;
        let running = sage_acp_core::process::launch_fixture_for_test(owner.runtime_epoch.get());
        let (_, _, control) = running.into_parts();
        let runner = LiveRunnerHandle::new(Arc::new(DriverMailbox::new().unwrap()), control);
        let host = Arc::new(sage_acp_runtime::RuntimeHost::start(TestRuntime::default()).unwrap());
        host.activate(owner.clone()).unwrap();
        service.install_runtime_for_test(owner.clone(), host);
        let prepared = service.codex_gate.prepare_live().unwrap();
        let active = service.codex_gate.begin(&prepared).unwrap();
        super::super::observe_runner_failure_for_test(
            &service.lane_at(0).runtime,
            &owner,
            &runner,
            &service.lane_at(0).codex_recovery,
            Arc::new(std::sync::Mutex::new(Some(active))),
        );

        assert!(matches!(
            service
                .lane_at(0)
                .reclaim_zero_process_runner_capacity(Instant::now() + Duration::from_millis(50)),
            Err(sage_acp_runtime::HostError::RecoveryRequired)
        ));
        assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_some());
        assert!(service.lane_at(0).scheduler.active().is_some());
        service.shutdown_blocking().unwrap();
    });
}

#[test]
fn drop_attempts_persistent_recovery_at_most_twice_before_forced_cleanup() {
    let database = crate::test_support::open_database(std::path::Path::new(":memory:")).unwrap();
    let service = AcpService::new(database).unwrap();
    let before = super::super::super::shutdown::DROP_RECOVERY_ATTEMPTS
        .load(std::sync::atomic::Ordering::Acquire);
    service
        .codex_runtime_release_fail_always
        .store(true, std::sync::atomic::Ordering::Release);
    service
        .lane_at(0)
        .retain_codex_recovery(PendingCodexRecovery::RuntimeProjection {
            owner: RuntimeOwner {
                project_id: SageProjectId::parse("project-drop").unwrap(),
                chat_id: SageChatId::parse("chat-drop").unwrap(),
                session_id: sage_acp_protocol::contract::SageAgentSessionId::parse("session-drop")
                    .unwrap(),
                runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            },
            proof: ZeroProcessProof::confirmed_for_test(RuntimeOwner {
                project_id: SageProjectId::parse("project-drop").unwrap(),
                chat_id: SageChatId::parse("chat-drop").unwrap(),
                session_id: sage_acp_protocol::contract::SageAgentSessionId::parse("session-drop")
                    .unwrap(),
                runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            }),
        });
    drop(service);
    let attempts = super::super::super::shutdown::DROP_RECOVERY_ATTEMPTS
        .load(std::sync::atomic::Ordering::Acquire)
        .saturating_sub(before);
    assert!(attempts <= 2);
}

#[test]
fn effect_unknown_send_retains_the_exact_host_until_bounded_shutdown_without_replay() {
    let (service, owner, trace) = service_with_operation_recovery(OperationFailure::Send);

    assert!(matches!(
        service.send_codex_turn(prepare_turn(&owner)),
        Err(CodexSessionError::Recovery)
    ));
    assert_eq!(trace.lock().unwrap().send, 1);
    assert!(matches!(
        service.lane_at(0).runtime.for_owner(&owner),
        Err(super::super::super::runtime_slot::RuntimeSlotError::Recovery)
    ));
    assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_some());
    assert!(matches!(
        service.send_codex_turn(prepare_turn(&owner)),
        Err(CodexSessionError::Recovery)
    ));
    assert_eq!(trace.lock().unwrap().send, 1, "prompt was replayed");
    let command = close_session(&owner);
    assert!(matches!(
        service.close_codex_session(command),
        Err(CodexSessionError::Recovery)
    ));
    assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_none());
    assert!(service.lane_at(0).runtime.active().is_none());
    let trace = trace.lock().unwrap();
    assert_eq!(trace.send, 1, "prompt was replayed");
    assert_eq!(trace.close, 0, "normal close was dispatched");
    drop(trace);
    assert_recovered_runtime_is_cold(&service, &owner);
    service.shutdown_blocking().unwrap();
}

#[test]
fn native_end_proves_zero_process_and_terminalizes_the_exact_runtime() {
    let (service, owner) = crate::test_support::block_on(ready_runtime_fixture("native-end"));
    let host = Arc::new(
        sage_acp_runtime::RuntimeHost::start_with_shutdown_recovery(
            TestRuntime::default(),
            Arc::new(SuccessfulShutdownRecovery(owner.runtime_epoch.get())),
        )
        .unwrap(),
    );
    host.activate(owner.clone()).unwrap();
    service.install_runtime_for_test(owner.clone(), host);

    service.end_session_natively(owner.clone()).unwrap();

    assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_none());
    assert!(service.lane_at(0).scheduler.active().is_none());
    assert_recovered_runtime_is_cold(&service, &owner);
    service.shutdown_blocking().unwrap();
}

#[test]
fn native_end_without_native_proof_refuses_without_mutating_the_runtime() {
    let (service, owner) =
        crate::test_support::block_on(ready_runtime_fixture("native-end-no-proof"));
    let host = Arc::new(sage_acp_runtime::RuntimeHost::start(TestRuntime::default()).unwrap());
    host.activate(owner.clone()).unwrap();
    service.install_runtime_for_test(owner.clone(), Arc::clone(&host));

    assert!(matches!(
        service.end_session_natively(owner.clone()),
        Err(CodexSessionError::Recovery)
    ));
    assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_none());
    assert!(service.lane_at(0).scheduler.active().is_some());
    assert!(service.lane_at(0).runtime.for_owner(&owner).is_ok());
    assert!(service.lane_at(0).runtime.for_owner(&owner).is_ok());
    service.shutdown_blocking().unwrap();
}

#[test]
fn native_end_retries_its_exact_retained_recovery() {
    let (service, owner) = crate::test_support::block_on(ready_runtime_fixture("native-end-retry"));
    let attempts = Arc::new(AtomicUsize::new(0));
    let host = Arc::new(
        sage_acp_runtime::RuntimeHost::start_with_shutdown_recovery(
            TestRuntime::default(),
            Arc::new(RetryingShutdownRecovery {
                attempts: Arc::clone(&attempts),
                epoch: owner.runtime_epoch.get(),
            }),
        )
        .unwrap(),
    );
    host.activate(owner.clone()).unwrap();
    service.install_runtime_for_test(owner.clone(), host);

    assert!(matches!(
        service.end_session_natively(owner.clone()),
        Err(CodexSessionError::Recovery)
    ));
    assert_eq!(attempts.load(Ordering::Acquire), 1);
    assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_some());

    service.end_session_natively(owner.clone()).unwrap();
    assert_eq!(attempts.load(Ordering::Acquire), 2);
    assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_none());
    assert_recovered_runtime_is_cold(&service, &owner);
    service.shutdown_blocking().unwrap();
}

#[test]
fn native_end_preserves_its_terminal_outcome_against_inflight_and_late_config_recovery() {
    let (service, owner) =
        crate::test_support::block_on(ready_runtime_fixture("native-end-in-flight"));
    let (entered_sender, entered_receiver) = std::sync::mpsc::sync_channel(1);
    let (release_sender, release_receiver) = std::sync::mpsc::sync_channel(1);
    let host = Arc::new(
        sage_acp_runtime::RuntimeHost::start_with_shutdown_recovery(
            TestRuntime::default(),
            Arc::new(BlockingShutdownRecovery {
                entered: entered_sender,
                release: Mutex::new(release_receiver),
                epoch: owner.runtime_epoch.get(),
            }),
        )
        .unwrap(),
    );
    host.activate(owner.clone()).unwrap();
    service.install_runtime_for_test(owner.clone(), Arc::clone(&host));

    let result = std::thread::scope(|scope| {
        let worker = scope.spawn(|| service.end_session_natively(owner.clone()));
        entered_receiver
            .recv_timeout(Duration::from_secs(1))
            .unwrap();

        assert_native_end_in_flight(&service, &owner, &host);
        service.retain_config_effect_recovery(owner.clone(), Arc::clone(&host));
        service.lane_at(0).forget_stale_owner_recovery(&owner);
        assert!(matches!(
            service.reclaim_zero_process_capacity(Instant::now() + Duration::from_millis(50)),
            Err(sage_acp_runtime::HostError::RecoveryRequired)
        ));
        assert_native_end_in_flight(&service, &owner, &host);
        assert!(service.lane_at(0).scheduler.active().is_some());

        release_sender.send(()).unwrap();
        worker.join().unwrap()
    });

    result.unwrap();
    assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_none());
    assert!(service.lane_at(0).scheduler.active().is_none());
    service.retain_config_effect_recovery(owner.clone(), host);
    assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_none());
    assert_recovered_runtime_is_cold(&service, &owner);
    service.shutdown_blocking().unwrap();
}

#[test]
fn shutdown_retry_keeps_native_end_inflight_when_a_runner_fails() {
    let (service, owner) =
        crate::test_support::block_on(ready_runtime_fixture("native-end-shutdown"));
    let (entered_sender, entered_receiver) = std::sync::mpsc::sync_channel(1);
    let (release_sender, release_receiver) = std::sync::mpsc::sync_channel(1);
    let host = Arc::new(
        sage_acp_runtime::RuntimeHost::start_with_shutdown_recovery(
            TestRuntime::default(),
            Arc::new(BlockingShutdownRecovery {
                entered: entered_sender,
                release: Mutex::new(release_receiver),
                epoch: owner.runtime_epoch.get(),
            }),
        )
        .unwrap(),
    );
    host.activate(owner.clone()).unwrap();
    service.install_runtime_for_test(owner.clone(), Arc::clone(&host));
    service.lane_at(0).runtime.mark_recovery(&owner).unwrap();
    service
        .lane_at(0)
        .retain_codex_recovery(PendingCodexRecovery::LiveHost(LiveHostRecovery {
            owner: owner.clone(),
            host: Arc::clone(&host),
            phase: LiveHostRecoveryPhase::NativeEnd,
        }));
    let running = sage_acp_core::process::launch_fixture_for_test(owner.runtime_epoch.get());
    let (_, _, control) = running.into_parts();
    control
        .terminate_zero(sage_acp_core::process::TreeExit::ProtocolFailure)
        .unwrap();
    let runner = LiveRunnerHandle::new(Arc::new(DriverMailbox::new().unwrap()), control);

    let result = std::thread::scope(|scope| {
        let worker = scope
            .spawn(|| service.shutdown_codex_recovery(Instant::now() + Duration::from_secs(1)));
        entered_receiver
            .recv_timeout(Duration::from_secs(1))
            .unwrap();
        super::super::observe_runner_failure_for_test(
            &service.lane_at(0).runtime,
            &owner,
            &runner,
            &service.lane_at(0).codex_recovery,
            Arc::new(std::sync::Mutex::new(None)),
        );
        assert_native_end_in_flight(&service, &owner, &host);

        release_sender.send(()).unwrap();
        worker.join().unwrap()
    });

    assert!(result.unwrap());
    assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_none());
    assert!(service.lane_at(0).scheduler.active().is_none());
    assert_recovered_runtime_is_cold(&service, &owner);
    service.shutdown_blocking().unwrap();
}

#[test]
fn close_recovery_keeps_live_authority_inflight_when_a_runner_fails() {
    let (service, owner) = crate::test_support::block_on(ready_runtime_fixture("close-inflight"));
    let (entered_sender, entered_receiver) = std::sync::mpsc::sync_channel(1);
    let (release_sender, release_receiver) = std::sync::mpsc::sync_channel(1);
    let host = Arc::new(
        sage_acp_runtime::RuntimeHost::start(TestRuntime::blocking_close(
            entered_sender,
            release_receiver,
        ))
        .unwrap(),
    );
    host.activate(owner.clone()).unwrap();
    service.install_runtime_for_test(owner.clone(), Arc::clone(&host));
    let command = close_session(&owner);
    assert!(matches!(
        service.close_codex_session(command.clone()),
        Err(CodexSessionError::Recovery)
    ));
    let running = sage_acp_core::process::launch_fixture_for_test(owner.runtime_epoch.get());
    let (_, _, control) = running.into_parts();
    control
        .terminate_zero(sage_acp_core::process::TreeExit::ProtocolFailure)
        .unwrap();
    let runner = LiveRunnerHandle::new(Arc::new(DriverMailbox::new().unwrap()), control);

    let result = std::thread::scope(|scope| {
        let worker = scope.spawn(|| service.close_codex_session(command));
        entered_receiver
            .recv_timeout(Duration::from_secs(1))
            .unwrap();
        super::super::observe_runner_failure_for_test(
            &service.lane_at(0).runtime,
            &owner,
            &runner,
            &service.lane_at(0).codex_recovery,
            Arc::new(std::sync::Mutex::new(None)),
        );
        service.lane_at(0).retain_live_failure_recovery(
            owner.clone(),
            Arc::clone(&host),
            LiveHostRecoveryPhase::SendEffect,
        );

        release_sender.send(()).unwrap();
        worker.join().unwrap()
    });

    assert!(matches!(result, Ok(sage_acp_runtime::HostOutcome::Closed)));
    assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_none());
    assert!(service.lane_at(0).runtime.active().is_none());
    service.shutdown_blocking().unwrap();
}

fn assert_native_end_in_flight(
    service: &AcpService,
    owner: &RuntimeOwner,
    host: &Arc<RuntimeHost>,
) {
    let lane = service.lane_at(0);
    let retained = lane.codex_recovery.lock().unwrap();
    let Some(PendingCodexRecovery::LiveHost(LiveHostRecovery {
        owner: current_owner,
        host: current_host,
        phase: LiveHostRecoveryPhase::NativeEndInFlight,
    })) = retained.as_ref()
    else {
        panic!("native End recovery was not retained in flight");
    };
    assert_eq!(current_owner, owner);
    assert!(Arc::ptr_eq(current_host, host));
}

#[test]
fn public_close_retries_managed_shutdown_without_replaying_the_uncertain_effect() {
    let (service, owner) = crate::test_support::block_on(ready_runtime_fixture("managed-retry"));
    let trace = Arc::new(std::sync::Mutex::new(OperationTrace::default()));
    let attempts = Arc::new(AtomicUsize::new(0));
    let host = Arc::new(
        sage_acp_runtime::RuntimeHost::start_with_shutdown_recovery(
            TestRuntime::scripted(OperationFailure::Send, Arc::clone(&trace)),
            Arc::new(RetryingShutdownRecovery {
                attempts: Arc::clone(&attempts),
                epoch: owner.runtime_epoch.get(),
            }),
        )
        .unwrap(),
    );
    host.activate(owner.clone()).unwrap();
    service.install_runtime_for_test(owner.clone(), host);
    assert!(matches!(
        service.send_codex_turn(prepare_turn(&owner)),
        Err(CodexSessionError::Recovery)
    ));
    service
        .codex_runtime_release_fail_once
        .store(true, Ordering::Release);

    let command = close_session(&owner);
    assert!(matches!(
        service.close_codex_session(command.clone()),
        Err(CodexSessionError::Recovery)
    ));
    assert_eq!(attempts.load(Ordering::Acquire), 1);
    assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_some());
    assert!(matches!(
        service.lane_at(0).runtime.for_owner(&owner),
        Err(super::super::super::runtime_slot::RuntimeSlotError::Recovery)
    ));

    assert!(matches!(
        service.close_codex_session(command.clone()),
        Err(CodexSessionError::Recovery)
    ));
    assert_eq!(attempts.load(Ordering::Acquire), 2);
    assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_some());
    assert!(matches!(
        service.lane_at(0).runtime.for_owner(&owner),
        Err(super::super::super::runtime_slot::RuntimeSlotError::Recovery)
    ));

    assert!(matches!(
        service.close_codex_session(command),
        Err(CodexSessionError::Recovery)
    ));
    assert_eq!(attempts.load(Ordering::Acquire), 2);
    assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_none());
    assert!(service.lane_at(0).runtime.active().is_none());
    let trace = trace.lock().unwrap();
    assert_eq!(trace.send, 1, "send was replayed");
    assert_eq!(trace.close, 0, "normal close was dispatched");
    drop(trace);
    assert_recovered_runtime_is_cold(&service, &owner);
    service.shutdown_blocking().unwrap();
}

#[test]
fn replacement_park_after_host_timeout_uses_zero_token_recovery() {
    let (service, owner) =
        crate::test_support::block_on(ready_runtime_fixture("replacement-timeout"));
    let (entered_sender, entered_receiver) = std::sync::mpsc::sync_channel(1);
    let (release_sender, release_receiver) = std::sync::mpsc::sync_channel(1);
    let host = Arc::new(
        RuntimeHost::start_with_timeout_and_shutdown_recovery(
            TestRuntime::blocking_prepare(entered_sender, release_receiver),
            Duration::from_millis(20),
            Arc::new(SuccessfulShutdownRecovery(owner.runtime_epoch.get())),
        )
        .unwrap(),
    );
    host.without_timeout_override(|| host.activate(owner.clone()))
        .unwrap();
    service.install_runtime_for_test(owner.clone(), Arc::clone(&host));
    assert!(service.lane_at(0).scheduler.active().is_some());

    let timed_out = {
        let host = Arc::clone(&host);
        let intent = sage_acp_runtime::HostPromptIntent {
            command: prepare_turn(&owner),
            access_mode: sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly,
        };
        std::thread::spawn(move || host.prepare_prompt(intent))
    };
    entered_receiver
        .recv_timeout(Duration::from_secs(1))
        .unwrap();
    assert!(matches!(
        timed_out.join().unwrap(),
        Err(sage_acp_runtime::HostError::Deadline)
    ));
    assert!(host.is_awaiting_exit());
    release_sender.send(()).unwrap();

    service.lane_at(0).retain_live_failure_recovery(
        owner.clone(),
        Arc::clone(&host),
        LiveHostRecoveryPhase::ReplacementPark,
    );
    assert!(service.lane_at(0).scheduler.active().is_some());
    assert!(matches!(
        service.shutdown_codex_recovery(Instant::now() + Duration::from_secs(1)),
        Ok(true)
    ));
    assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_none());
    assert!(service.lane_at(0).scheduler.active().is_none());
    assert_recovered_runtime_is_cold(&service, &owner);
    service.shutdown_blocking().unwrap();
}

#[test]
fn unsettled_replacement_park_preserves_its_owner_and_other_admission_capacity() {
    let (service, owner) =
        crate::test_support::block_on(ready_runtime_fixture("replacement-capacity"));
    let host = Arc::new(
        RuntimeHost::start_with_shutdown_recovery(
            TestRuntime::scripted(
                OperationFailure::Shutdown,
                Arc::new(Mutex::new(OperationTrace::default())),
            ),
            Arc::new(RetryingShutdownRecovery {
                attempts: Arc::new(AtomicUsize::new(0)),
                epoch: owner.runtime_epoch.get(),
            }),
        )
        .unwrap(),
    );
    host.activate(owner.clone()).unwrap();
    service.install_runtime_for_test(owner.clone(), Arc::clone(&host));
    service.lane_at(0).retain_live_failure_recovery(
        owner.clone(),
        host,
        LiveHostRecoveryPhase::ReplacementPark,
    );
    let revision = service
        .load_chat_page(owner.project_id.clone(), owner.chat_id.clone(), None)
        .unwrap()
        .projection_revision;
    let newcomer = RuntimeOwner {
        chat_id: SageChatId::parse("chat-newcomer").unwrap(),
        session_id: sage_acp_protocol::contract::SageAgentSessionId::parse("session-newcomer")
            .unwrap(),
        ..owner.clone()
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    let (available, claim) = service.claim_activation_lane(&newcomer, deadline).unwrap();
    assert!(available.runtime.is_empty());
    assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_some());
    drop(claim);
    let (held, claim) = service.claim_activation_lane(&owner, deadline).unwrap();
    assert_eq!(held.runtime.owner(), Some(owner.clone()));
    assert!(matches!(
        held.runtime.for_owner(&owner),
        Err(super::super::super::runtime_slot::RuntimeSlotError::Recovery)
    ));
    assert_eq!(
        service
            .load_chat_page(owner.project_id.clone(), owner.chat_id.clone(), None)
            .unwrap()
            .projection_revision,
        revision
    );
    drop(claim);
    service.shutdown_blocking().unwrap();
}

#[test]
fn steer_ack_timeout_keeps_runtime_live_for_an_explicit_retry() {
    let (service, owner) =
        crate::test_support::block_on(ready_runtime_fixture("steer-ack-timeout"));
    let pending = Arc::new(Mutex::new(None));
    let attempts = Arc::new(AtomicUsize::new(0));
    let host = Arc::new(
        RuntimeHost::start_with_timeout_and_shutdown_recovery(
            TestRuntime::delayed_first_steer(Arc::clone(&pending), Arc::clone(&attempts)),
            Duration::from_millis(30),
            Arc::new(SuccessfulShutdownRecovery(owner.runtime_epoch.get())),
        )
        .unwrap(),
    );
    host.without_timeout_override(|| {
        host.activate(owner.clone())?;
        host.send(sage_acp_runtime::HostPromptIntent {
            command: prepare_turn(&owner),
            access_mode: sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly,
        })
        .map_err(|failure| failure.error)?;
        Ok::<(), sage_acp_runtime::HostError>(())
    })
    .unwrap();
    service.install_runtime_for_test(owner.clone(), Arc::clone(&host));
    let intent = sage_acp_runtime::HostSteerIntent {
        owner: owner.clone(),
        turn_id: sage_acp_protocol::contract::SageTurnId::parse("turn-operation-recovery").unwrap(),
        prompt: crate::transcript_quote::Prompt::new("prompt", "Please steer").unwrap(),
        client_message_id: sage_acp_protocol::contract::RequiredText::new(
            "clientMessageId",
            "queued-one",
        )
        .unwrap(),
    };

    let error = host.steer(intent.clone()).unwrap_err();
    let _ = service.lane_at(0).retain_live_host_error(
        owner.clone(),
        Arc::clone(&host),
        LiveHostRecoveryPhase::SendEffect,
        error,
    );
    assert!(service.lane_at(0).runtime.for_owner(&owner).is_ok());
    assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_none());
    assert_eq!(
        host.steer(intent),
        Ok(sage_acp_runtime::HostOutcome::SteerQueued)
    );
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    drop(pending.lock().unwrap().take());
    service.shutdown_blocking().unwrap();
}

#[test]
fn projection_journal_conversion_failure_retains_the_exact_handoff() {
    crate::test_support::block_on(async {
        let (service, abort, journal, host) = projection_start_fixture(false).await;

        assert!(matches!(
            service.lane_at(0).recover_projection_authorities(
                &abort,
                journal,
                sage_acp_core::process::ZeroProcessToken::for_test(1),
                host,
                None,
            ),
            Err(CodexSessionError::Recovery)
        ));
        assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_some());
        assert!(matches!(
            service.lane_at(0).runtime.for_owner(&abort.owner),
            Err(super::super::super::runtime_slot::RuntimeSlotError::Recovery)
        ));
    });
}

#[test]
fn projection_zero_proof_conversion_failure_retains_lease_token_and_host() {
    crate::test_support::block_on(async {
        let (service, abort, journal, host) = projection_start_fixture(true).await;

        assert!(matches!(
            service.lane_at(0).recover_projection_authorities(
                &abort,
                journal,
                sage_acp_core::process::ZeroProcessToken::for_test(2),
                host,
                None,
            ),
            Err(CodexSessionError::Recovery)
        ));
        assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_some());
        assert!(matches!(
            service.lane_at(0).runtime.for_owner(&abort.owner),
            Err(super::super::super::runtime_slot::RuntimeSlotError::Recovery)
        ));
    });
}

async fn projection_start_fixture(
    recovery_journal: bool,
) -> (
    AcpService,
    ActivationAbortIntent,
    CoordinatorActivationJournal,
    Arc<RuntimeHost>,
) {
    let database = crate::test_support::open_database(std::path::Path::new(":memory:")).unwrap();
    let root = std::env::current_dir().unwrap().canonicalize().unwrap();
    let project = database.create_project_with_chat(&root).unwrap();
    let bootstrap = database.bootstrap_snapshot().unwrap();
    let project_id = SageProjectId::parse(project.id).unwrap();
    let chat_id = SageChatId::parse(bootstrap.active_tab_id.unwrap()).unwrap();
    let service = AcpService::new(database).unwrap();
    let revision = service
        .load_chat_page(project_id.clone(), chat_id.clone(), None)
        .unwrap()
        .projection_revision;
    let started = service
        .lane_at(0)
        .sessions
        .start_session(StartSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            expected_projection_revision: revision,
            client_intent_id: ClientIntentId::new(),
            binding_id: BindingId::new("bindingId", "projection-recovery").unwrap(),
            binding_digest: "41".repeat(32),
            harness_version: None,
            model_id: None,
            now_millis: sage_core::time::now_millis(),
        })
        .await
        .unwrap();
    let owner = RuntimeOwner {
        project_id: project_id.clone(),
        chat_id: chat_id.clone(),
        session_id: started.session_id.clone(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    };
    let lease = service
        .lane_at(0)
        .sessions
        .activate_session(ActivateSessionCommand {
            project_id,
            chat_id,
            expected_projection_revision: started.projection_revision,
            client_intent_id: ClientIntentId::new(),
            session_id: started.session_id,
            runtime_epoch: owner.runtime_epoch,
            artifact_digest: "42".repeat(32),
            now_millis: sage_core::time::now_millis(),
        })
        .await
        .unwrap();
    let mut journal = CoordinatorActivationJournal::new(lease);
    if recovery_journal {
        journal.set_recovery_phase_for_test();
    } else {
        journal.set_shutdown_phase_for_test(true);
    }
    let host = Arc::new(RuntimeHost::start(TestRuntime::default()).unwrap());
    host.activate(owner.clone()).unwrap();
    service.install_runtime_for_test(owner.clone(), Arc::clone(&host));
    let abort = ActivationAbortIntent {
        owner: owner.clone(),
        binding_digest: "41".repeat(32),
        artifact_digest: "42".repeat(32),
    };
    (service, abort, journal, host)
}

#[test]
fn effect_unknown_cancel_retains_its_exact_host_without_redispatch() {
    let (service, owner, trace) = service_with_operation_recovery(OperationFailure::Cancel);
    assert!(service.send_codex_turn(prepare_turn(&owner)).is_ok());
    let intent = sage_acp_runtime::HostCancelIntent {
        owner: owner.clone(),
        turn_id: sage_acp_protocol::contract::SageTurnId::parse("turn-operation-recovery").unwrap(),
        client_intent_id: ClientIntentId::new(),
        now_millis: sage_core::time::now_millis(),
    };

    assert!(matches!(
        service.cancel_codex_turn(intent),
        Err(CodexSessionError::Recovery)
    ));
    assert!(matches!(
        service.close_codex_session(close_session(&owner)),
        Err(CodexSessionError::Recovery)
    ));
    assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_none());
    assert!(service.lane_at(0).runtime.active().is_none());
    let trace = trace.lock().unwrap();
    assert_eq!(trace.cancel, 1, "cancel was redispatched");
    assert_eq!(trace.close, 0, "normal close was dispatched");
    drop(trace);
    assert_recovered_runtime_is_cold(&service, &owner);
    service.shutdown_blocking().unwrap();
}

#[test]
fn close_effect_retry_failure_reinserts_the_exact_close_authority() {
    let (service, owner, trace) = service_with_operation_recovery(OperationFailure::CloseEffect);
    let command = close_session(&owner);
    assert!(matches!(
        service.close_codex_session(command.clone()),
        Err(CodexSessionError::Recovery)
    ));
    assert!(matches!(
        service.close_codex_session(command),
        Err(CodexSessionError::Intent)
    ));
    assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_some());
    assert!(matches!(
        service.lane_at(0).runtime.for_owner(&owner),
        Err(super::super::super::runtime_slot::RuntimeSlotError::Recovery)
    ));
    assert_eq!(trace.lock().unwrap().close, 2);

    assert!(
        service
            .shutdown_codex_recovery(Instant::now() + Duration::from_secs(1))
            .is_ok()
    );
    service.shutdown_blocking().unwrap();
}

#[test]
fn shutdown_failure_after_close_retries_shutdown_without_closing_twice() {
    let (service, owner, trace) = service_with_operation_recovery(OperationFailure::Shutdown);
    let command = close_session(&owner);
    assert!(matches!(
        service.close_codex_session(command.clone()),
        Err(CodexSessionError::Recovery)
    ));
    assert!(matches!(
        service.close_codex_session(command),
        Ok(sage_acp_runtime::HostOutcome::Closed)
    ));
    let trace = trace.lock().unwrap();
    assert_eq!(trace.close, 1, "close was repeated after it completed");
    assert_eq!(trace.shutdown, 2);
    drop(trace);
    assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_none());
    assert!(service.lane_at(0).runtime.active().is_none());
    service.shutdown_blocking().unwrap();
}

fn service_with_operation_recovery(
    failure: OperationFailure,
) -> (
    AcpService,
    RuntimeOwner,
    Arc<std::sync::Mutex<OperationTrace>>,
) {
    let (service, owner) = crate::test_support::block_on(ready_runtime_fixture("operation"));
    let trace = Arc::new(std::sync::Mutex::new(OperationTrace::default()));
    let host = Arc::new(
        sage_acp_runtime::RuntimeHost::start_with_shutdown_recovery(
            TestRuntime::scripted(failure, Arc::clone(&trace)),
            Arc::new(SuccessfulShutdownRecovery(owner.runtime_epoch.get())),
        )
        .unwrap(),
    );
    host.activate(owner.clone()).unwrap();
    service.install_runtime_for_test(owner.clone(), host);
    (service, owner, trace)
}

fn close_session(owner: &RuntimeOwner) -> sage_acp_store::store::CloseSessionCommand {
    sage_acp_store::store::CloseSessionCommand {
        project_id: owner.project_id.clone(),
        chat_id: owner.chat_id.clone(),
        expected_projection_revision: sage_acp_protocol::contract::ProjectionRevision::ZERO,
        client_intent_id: ClientIntentId::new(),
        session_id: owner.session_id.clone(),
        runtime_epoch: owner.runtime_epoch,
        now_millis: sage_core::time::now_millis(),
    }
}

#[test]
fn native_end_refuses_to_replace_an_existing_recovery() {
    let (service, owner) =
        crate::test_support::block_on(ready_runtime_fixture("native-end-existing"));
    let host = Arc::new(
        sage_acp_runtime::RuntimeHost::start_with_shutdown_recovery(
            TestRuntime::default(),
            Arc::new(SuccessfulShutdownRecovery(owner.runtime_epoch.get())),
        )
        .unwrap(),
    );
    host.activate(owner.clone()).unwrap();
    service.install_runtime_for_test(owner.clone(), Arc::clone(&host));
    service.lane_at(0).runtime.mark_recovery(&owner).unwrap();
    service
        .lane_at(0)
        .retain_codex_recovery(PendingCodexRecovery::LiveHost(LiveHostRecovery {
            owner: owner.clone(),
            host,
            phase: LiveHostRecoveryPhase::SendEffect,
        }));

    assert!(matches!(
        service.end_session_natively(owner.clone()),
        Err(CodexSessionError::Recovery)
    ));
    assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_some());
    assert!(service.lane_at(0).scheduler.active().is_some());
    service.shutdown_blocking().unwrap();
}

fn insert_sending_turn(service: &AcpService, owner: &RuntimeOwner) {
    service
        .database
        .connection()
        .execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,
                 state,delivery_state,revision,created_at,updated_at,terminal_at)
             VALUES('turn-operation-recovery',?1,?2,?3,?4,0,'intent-sign-in','sending','notWritten',0,1,1,NULL)",
            rusqlite::params![
                owner.project_id.as_str(),
                owner.chat_id.as_str(),
                owner.session_id.as_str(),
                owner.runtime_epoch.get() as i64
            ],
        )
        .unwrap();
}

fn turn_state(
    service: &AcpService,
    owner: &RuntimeOwner,
) -> sage_acp_protocol::lifecycle::TurnState {
    service
        .load_chat_page(owner.project_id.clone(), owner.chat_id.clone(), None)
        .unwrap()
        .turns
        .as_slice()
        .iter()
        .find(|turn| turn.id.as_str() == "turn-operation-recovery")
        .unwrap()
        .state
}

#[test]
fn a_refused_sign_in_prompt_settles_its_turn_and_frees_the_lane() {
    let (service, owner, trace) = service_with_operation_recovery(OperationFailure::SignIn);
    insert_sending_turn(&service, &owner);
    let failure = service
        .send_session_turn(sage_acp_runtime::HostPromptIntent {
            command: prepare_turn(&owner),
            access_mode: sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly,
        })
        .unwrap_err();
    assert!(matches!(failure.error, CodexSessionError::SignInRequired));
    assert_eq!(trace.lock().unwrap().send, 1);
    assert!(turn_state(&service, &owner).is_terminal());
    assert!(service.lane_for(&owner).is_none(), "the lane is free again");
    assert_recovered_runtime_is_cold(&service, &owner);
    assert!(matches!(
        service.cancel_codex_turn(cancel_intent(&owner)),
        Ok(sage_acp_runtime::HostOutcome::CancelQueued)
    ));
    service.shutdown_blocking().unwrap();
}

#[test]
fn cancel_settles_a_turn_whose_host_failed_closed() {
    let (service, owner, _trace) = service_with_operation_recovery(OperationFailure::SignIn);
    insert_sending_turn(&service, &owner);
    let host = service.host_for(&owner).unwrap();
    assert_eq!(
        host.send(sage_acp_runtime::HostPromptIntent {
            command: prepare_turn(&owner),
            access_mode: sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly,
        }),
        Err(sage_acp_core::prompt_send::PromptSendError::unknown(
            sage_acp_runtime::HostError::SignInRequired
        ))
    );
    assert!(matches!(
        host.cancel(cancel_intent(&owner)),
        Err(sage_acp_runtime::HostError::Intent)
    ));
    assert!(matches!(
        service.cancel_codex_turn(cancel_intent(&owner)),
        Ok(sage_acp_runtime::HostOutcome::CancelQueued)
    ));
    assert!(turn_state(&service, &owner).is_terminal());
    assert!(service.lane_for(&owner).is_none());
    service.shutdown_blocking().unwrap();
}

fn cancel_intent(owner: &RuntimeOwner) -> sage_acp_runtime::HostCancelIntent {
    sage_acp_runtime::HostCancelIntent {
        owner: owner.clone(),
        turn_id: sage_acp_protocol::contract::SageTurnId::parse("turn-operation-recovery").unwrap(),
        client_intent_id: ClientIntentId::new(),
        now_millis: sage_core::time::now_millis(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn refused_prompt_recovery_allows_other_async_work_to_progress() {
    let (service, owner) = ready_runtime_fixture("refused-progress").await;
    let trace = Arc::new(Mutex::new(OperationTrace::default()));
    let (entered, waiting) = std::sync::mpsc::sync_channel(1);
    let (release, released) = std::sync::mpsc::sync_channel(1);
    let host = Arc::new(
        sage_acp_runtime::RuntimeHost::start_with_shutdown_recovery(
            TestRuntime::scripted(OperationFailure::SignIn, trace),
            Arc::new(BlockingShutdownRecovery {
                entered,
                release: Mutex::new(released),
                epoch: owner.runtime_epoch.get(),
            }),
        )
        .unwrap(),
    );
    host.activate(owner.clone()).unwrap();
    service.install_runtime_for_test(owner.clone(), host);
    insert_sending_turn(&service, &owner);
    let progress = tokio::spawn(async move {
        loop {
            if waiting.try_recv().is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        release.send(()).unwrap();
    });
    let failure = service
        .send_session_turn(sage_acp_runtime::HostPromptIntent {
            command: prepare_turn(&owner),
            access_mode: sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly,
        })
        .unwrap_err();
    progress.await.unwrap();
    assert!(matches!(failure.error, CodexSessionError::SignInRequired));
    assert!(turn_state(&service, &owner).is_terminal());
    assert!(service.lane_for(&owner).is_none());
    service.shutdown_blocking().unwrap();
}

fn complete_a_turn(service: &AcpService, owner: &RuntimeOwner) {
    service
        .database
        .connection()
        .execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,
                 state,delivery_state,revision,created_at,updated_at,terminal_at)
             VALUES('turn-idle-release',?1,?2,?3,?4,0,'intent-idle-release','completed','correlated',0,1,1,1)",
            rusqlite::params![
                owner.project_id.as_str(),
                owner.chat_id.as_str(),
                owner.session_id.as_str(),
                owner.runtime_epoch.get() as i64
            ],
        )
        .unwrap();
}

fn runtime_epoch_is_live(service: &AcpService, owner: &RuntimeOwner) -> bool {
    service
        .database
        .connection()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM session_runtime_epochs WHERE chat_id=?1
               AND state IN ('starting','running','terminating'))",
            [owner.chat_id.as_str()],
            |row| row.get(0),
        )
        .unwrap()
}

fn idle_release_fixture(label: &str) -> (AcpService, RuntimeOwner) {
    idle_runtime_fixture(label, true, true)
}

fn idle_runtime_fixture(
    label: &str,
    resumable: bool,
    completed_turn: bool,
) -> (AcpService, RuntimeOwner) {
    idle_runtime_fixture_with(label, resumable, completed_turn, TestRuntime::default())
}

fn idle_runtime_fixture_with(
    label: &str,
    resumable: bool,
    completed_turn: bool,
    runtime: TestRuntime,
) -> (AcpService, RuntimeOwner) {
    let capabilities = sage_acp_protocol::intent::CapabilitySnapshotV1 {
        resume_session: resumable,
        native_background_terminals: runtime.terminals.is_some(),
        background_task_output_read: false,
        ..test_capabilities()
    };
    let (service, owner) =
        crate::test_support::block_on(ready_runtime_fixture_with(label, capabilities));
    if completed_turn {
        complete_a_turn(&service, &owner);
    }
    let host = Arc::new(
        sage_acp_runtime::RuntimeHost::start_with_shutdown_recovery(
            runtime,
            Arc::new(SuccessfulShutdownRecovery(owner.runtime_epoch.get())),
        )
        .unwrap(),
    );
    host.activate(owner.clone()).unwrap();
    service.install_runtime_for_test(owner.clone(), host);
    (service, owner)
}

const MINUTE: Duration = Duration::from_secs(60);

#[test]
fn an_idle_chat_out_of_view_releases_its_runtime_after_two_minutes() {
    let (service, owner) = idle_release_fixture("idle-hidden");
    let start = std::time::Instant::now();

    service.set_shown_chats([owner.chat_id.clone()]);
    assert_eq!(service.release_idle_runtimes(start + 3 * MINUTE), Some(0));
    assert!(service.lane_for(&owner).is_some());

    service.set_shown_chats([]);
    assert_eq!(service.release_idle_runtimes(start + MINUTE), Some(0));
    assert!(service.lane_for(&owner).is_some());
    assert_eq!(
        service.release_idle_runtimes(start + 2 * MINUTE + Duration::from_secs(1)),
        Some(1)
    );
    assert!(service.lane_for(&owner).is_none());
    assert!(service.lane_at(0).codex_recovery.lock().unwrap().is_none());
    assert!(
        !runtime_epoch_is_live(&service, &owner),
        "the parked runtime epoch is no longer live"
    );
    assert!(
        service.lane_at(0).scheduler.active().is_none(),
        "the lane is free for the next activation"
    );
    service.shutdown_blocking().unwrap();
}

#[test]
fn an_idle_chat_in_view_is_released_only_after_five_minutes() {
    let (service, owner) = idle_release_fixture("idle-shown");
    let start = std::time::Instant::now();
    service.set_shown_chats([owner.chat_id.clone()]);
    assert_eq!(service.release_idle_runtimes(start + 4 * MINUTE), Some(0));
    assert!(service.lane_for(&owner).is_some());
    assert_eq!(service.release_idle_runtimes(start + 5 * MINUTE), Some(1));
    assert!(service.lane_for(&owner).is_none());
    assert!(!runtime_epoch_is_live(&service, &owner));
    service.shutdown_blocking().unwrap();
}

#[test]
fn before_any_view_report_only_the_five_minute_rule_applies() {
    let (service, owner) = idle_release_fixture("idle-unreported");
    let start = std::time::Instant::now();
    assert_eq!(service.release_idle_runtimes(start + 3 * MINUTE), Some(0));
    assert_eq!(service.release_idle_runtimes(start + 4 * MINUTE), Some(0));
    assert!(service.lane_for(&owner).is_some());
    assert_eq!(service.release_idle_runtimes(start + 5 * MINUTE), Some(1));
    assert!(service.lane_for(&owner).is_none());
    service.shutdown_blocking().unwrap();
}

#[test]
fn a_lane_held_by_an_activation_keeps_an_idle_chat_runtime() {
    let (service, owner) = idle_release_fixture("idle-held");
    let start = std::time::Instant::now();
    service.set_shown_chats([]);
    {
        let _claim = service.claim_lane_activation_for_test(&owner);
        assert_eq!(service.release_idle_runtimes(start + 20 * MINUTE), Some(0));
        assert!(service.lane_for(&owner).is_some());
    }
    drop(service.claim_lane_activation_for_test(&owner));
    assert_eq!(service.release_idle_runtimes(start + 20 * MINUTE), Some(1));
    assert!(service.lane_for(&owner).is_none());
    service.shutdown_blocking().unwrap();
}

#[test]
fn an_idle_chat_whose_harness_is_answering_a_control_keeps_its_runtime() {
    let pending = Arc::new(Mutex::new(None));
    let runtime = TestRuntime {
        pending_native: Some(Arc::clone(&pending)),
        ..TestRuntime::default()
    };
    let (service, owner) = idle_runtime_fixture_with("idle-control", true, true, runtime);
    let start = std::time::Instant::now();
    service.set_shown_chats([]);
    let host = service.host_for(&owner).unwrap();
    let fork = {
        let owner = owner.clone();
        std::thread::spawn(move || {
            host.native_rpc(sage_acp_core::goal::NativeRpcIntent {
                owner,
                request: sage_acp_core::goal::NativeRpcRequest::ForkSession,
            })
        })
    };
    let waiting = std::time::Instant::now();
    while pending.lock().unwrap().is_none() {
        assert!(waiting.elapsed() < Duration::from_secs(1));
        std::thread::yield_now();
    }
    assert_eq!(service.release_idle_runtimes(start + 20 * MINUTE), Some(0));
    assert!(service.lane_for(&owner).is_some());
    let answer = pending.lock().unwrap().take().unwrap();
    answer.complete(Ok(sage_acp_core::goal::NativeRpcReply::Rejected));
    assert_eq!(
        fork.join().unwrap(),
        Ok(sage_acp_core::goal::NativeRpcReply::Rejected),
        "the control was answered, not cut off"
    );
    assert_eq!(service.release_idle_runtimes(start + 20 * MINUTE), Some(1));
    assert!(service.lane_for(&owner).is_none());
    service.shutdown_blocking().unwrap();
}

#[test]
fn an_eviction_park_takes_the_claim_made_when_its_lane_was_chosen() {
    let (service, owner) = idle_release_fixture("evict-claimed");
    let lane = service.lane_for(&owner).unwrap();
    let host = lane.runtime.for_owner(&owner).unwrap();
    *lane.eviction.lock().unwrap() = Some(host.claim_idle_park().unwrap());
    assert!(host.claim_idle_park().is_none());
    let deadline = crate::service::explicit_close_deadline();
    let parked = lane.park_idle_runtime_for_replacement(deadline);
    assert!(
        matches!(parked, Err(CodexSessionError::Recovery)),
        "the park went ahead and left its zero-process recovery: {parked:?}"
    );
    assert!(
        lane.eviction.lock().unwrap().is_none(),
        "the park took the claim"
    );
    assert!(lane.has_replacement_park_recovery());
    assert_eq!(lane.shutdown_codex_recovery(deadline), Ok(true));
    assert!(service.lane_for(&owner).is_none());
    service.shutdown_blocking().unwrap();
}

#[test]
fn a_chat_shown_again_is_kept_and_sweeping_ends_at_shutdown() {
    let (service, owner) = idle_release_fixture("idle-returned");
    let start = std::time::Instant::now();
    service.set_shown_chats([]);
    assert_eq!(service.release_idle_runtimes(start + MINUTE), Some(0));
    service.set_shown_chats([owner.chat_id.clone()]);
    assert_eq!(service.release_idle_runtimes(start + 4 * MINUTE), Some(0));
    assert!(service.lane_for(&owner).is_some());

    service.shutdown_blocking().unwrap();
    assert_eq!(service.release_idle_runtimes(start + 20 * MINUTE), None);
}

#[test]
fn a_session_that_cannot_resume_or_never_completed_a_turn_is_kept() {
    for (label, resumable, completed_turn) in [
        ("idle-unresumable", false, true),
        ("idle-unused", true, false),
    ] {
        let (service, owner) = idle_runtime_fixture(label, resumable, completed_turn);
        let start = std::time::Instant::now();
        service.set_shown_chats([]);
        assert_eq!(service.release_idle_runtimes(start + MINUTE), Some(0));
        assert_eq!(
            service.release_idle_runtimes(start + 30 * MINUTE),
            Some(0),
            "{label}"
        );
        assert!(service.lane_for(&owner).is_some(), "{label}");
        assert!(runtime_epoch_is_live(&service, &owner), "{label}");
        service.shutdown_blocking().unwrap();
    }
}

#[test]
fn a_chat_shown_again_while_a_sweep_runs_is_kept() {
    let (service, owner) = idle_release_fixture("idle-came-back");
    let start = std::time::Instant::now();
    service.set_shown_chats([]);
    assert_eq!(service.release_idle_runtimes(start + MINUTE), Some(0));
    let now = start + 3 * MINUTE;
    let due = service.idle_runtimes_due(now);
    assert_eq!(due.len(), 1);
    service.set_shown_chats([owner.chat_id.clone()]);
    let (index, due_owner, idle_since) = due.into_iter().next().unwrap();
    let deadline = crate::service::explicit_close_deadline();
    assert!(!service.park_idle_lane(index, &due_owner, idle_since, now, deadline));
    assert!(service.lane_for(&owner).is_some());
    assert!(runtime_epoch_is_live(&service, &owner));
    service.shutdown_blocking().unwrap();
}

#[test]
fn a_running_background_terminal_keeps_an_idle_runtime_until_it_ends() {
    let terminals = Arc::new(Mutex::new(Ok(
        sage_acp_core::goal::NativeRpcReply::BackgroundTerminals(vec![
            sage_acp_core::background_terminals::BackgroundTerminal {
                handle: "7".into(),
                command: "npm run dev".into(),
                cwd: None,
            },
        ]),
    )));
    let runtime = TestRuntime {
        terminals: Some(Arc::clone(&terminals)),
        ..TestRuntime::default()
    };
    let (service, owner) = idle_runtime_fixture_with("idle-terminal", true, true, runtime);
    let start = std::time::Instant::now();
    service.set_shown_chats([]);
    assert_eq!(service.release_idle_runtimes(start + MINUTE), Some(0));
    for minutes in [3, 6, 30] {
        assert_eq!(
            service.release_idle_runtimes(start + minutes * MINUTE),
            Some(0)
        );
        assert!(service.lane_for(&owner).is_some());
        assert!(runtime_epoch_is_live(&service, &owner));
    }
    *terminals.lock().unwrap() = Ok(sage_acp_core::goal::NativeRpcReply::BackgroundTerminals(
        Vec::new(),
    ));
    assert_eq!(service.release_idle_runtimes(start + 31 * MINUTE), Some(1));
    assert!(service.lane_for(&owner).is_none());
    assert!(!runtime_epoch_is_live(&service, &owner));
    service.shutdown_blocking().unwrap();
}

#[test]
fn a_running_background_task_on_the_surface_keeps_an_idle_runtime_until_it_ends() {
    use sage_acp_protocol::intent::session_event::{
        SessionActivity, SessionActivityState, SessionScopedEvent, SessionSurface,
    };
    let (service, owner) = idle_release_fixture("idle-task");
    let mut surface = SessionSurface::default();
    let mut report = |state| {
        surface.apply(
            owner.runtime_epoch.get(),
            &SessionScopedEvent::Activity(SessionActivity {
                id: sage_acp_protocol::intent::ExternalId::new("activity", "task-1").unwrap(),
                kind: sage_acp_protocol::contract::RequiredText::new("kind", "backgroundTask")
                    .unwrap(),
                label: sage_acp_protocol::contract::RequiredText::new("label", "npm run dev")
                    .unwrap(),
                state,
                progress: None,
                in_previous_turn: false,
                stoppable: true,
            }),
        );
        service
            .database
            .connection()
            .execute(
                "INSERT OR REPLACE INTO acp_session_surfaces
                 (session_id,project_id,chat_id,surface_json,revision,updated_at)
                 VALUES(?1,?2,?3,?4,1,1)",
                rusqlite::params![
                    owner.session_id.as_str(),
                    owner.project_id.as_str(),
                    owner.chat_id.as_str(),
                    serde_json::to_string(&surface).unwrap()
                ],
            )
            .unwrap();
    };
    report(SessionActivityState::Running);
    let start = std::time::Instant::now();
    service.set_shown_chats([owner.chat_id.clone()]);
    assert_eq!(service.release_idle_runtimes(start + 10 * MINUTE), Some(0));
    assert!(service.lane_for(&owner).is_some());
    report(SessionActivityState::Completed);
    assert_eq!(service.release_idle_runtimes(start + 11 * MINUTE), Some(1));
    assert!(service.lane_for(&owner).is_none());
    service.shutdown_blocking().unwrap();
}

#[test]
fn a_refused_or_gone_terminal_listing_never_keeps_an_idle_runtime_but_an_unknown_one_does() {
    use sage_acp_core::goal::NativeRpcReply;
    use sage_acp_runtime::HostError;
    for (label, answer, kept) in [
        ("idle-list-refused", Ok(NativeRpcReply::Rejected), false),
        ("idle-list-invalid", Err(HostError::Intent), false),
        ("idle-list-closed", Err(HostError::Closed), false),
        ("idle-list-busy", Err(HostError::State), true),
        ("idle-list-late", Err(HostError::Deadline), true),
        ("idle-list-unknown", Err(HostError::DeliveryUnknown), true),
    ] {
        let runtime = TestRuntime {
            terminals: Some(Arc::new(Mutex::new(answer))),
            ..TestRuntime::default()
        };
        let (service, owner) = idle_runtime_fixture_with(label, true, true, runtime);
        let start = std::time::Instant::now();
        service.set_shown_chats([]);
        assert_eq!(service.release_idle_runtimes(start + MINUTE), Some(0));
        assert_eq!(
            service.release_idle_runtimes(start + 3 * MINUTE),
            Some(usize::from(!kept)),
            "{label}"
        );
        assert_eq!(service.lane_for(&owner).is_some(), kept, "{label}");
        assert!(
            service.lane_at(0).codex_recovery.lock().unwrap().is_none(),
            "{label}"
        );
        service.shutdown_blocking().unwrap();
    }
}
