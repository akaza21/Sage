use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use sage_acp_core::{
    AdapterBatch, AdapterEgress, AdapterEvent, AdapterRuntimeError, EgressToken,
    IncrementalFrameDecoder, NativeRpcIntent, NativeRpcReply, NativeRpcRequest, OutboundFrame,
    Prompt,
    test_support::{ScriptedAdapter, idle_intent_snapshot},
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{ClientIntentId, ProjectGeneration},
    session_config::{ConfigId, ConfigIntent, ConfigMutation, ConfigRevision},
};
use sage_acp_store::{DatabaseAcpStore, PrepareTurnCommand};

use super::*;
use crate::{
    ActivatedSession, CompletedActivationDriverParts, DriverMailbox, HostOutcome, HostPromptIntent,
    IdleActivationParts, LiveRuntimeEngine, ProcessLivePort, SendCoordinator, SystemDriverClock,
    process_driver::{
        WorkerReply,
        test_support::cancel_dispatch_observation::support::{
            Authority, CancelTransport, Mapper, NoChildProcessControl, seed_activated_session,
        },
    },
};

const WAIT: Duration = Duration::from_secs(10);

fn wait_until(what: &str, ready: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !ready() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::yield_now();
    }
}

fn request() -> AdapterEgress {
    AdapterEgress::new(
        OutboundFrame::new(b"{}".to_vec()).unwrap(),
        EgressToken::request(1),
    )
}

fn first_message_survives_a_read(
    before_prepare: &[u8],
    before_dispatch: &[u8],
    after_dispatch: &[u8],
) {
    first_message_survives(false, [before_prepare, before_dispatch, after_dispatch]);
}

fn first_message_survives(
    settings_rejected: bool,
    [before_prepare, before_dispatch, after_dispatch]: [&[u8]; 3],
) {
    let root = sage_test_support::temp_dir::TestTempDir::new("sage-first-message-during-read");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let seeded = executor.block_on(seed_activated_session(
        root.path(),
        "chat-first-message",
        "First message",
        "first-message-journal",
        "binding-test",
        "11",
        "22",
        "intent-start",
        "intent-activate",
        "external-session",
        |database| DatabaseAcpStore::new(database.clone()),
    ));
    let owner = seeded.owner.clone();
    let writes = Arc::new(AtomicUsize::new(0));
    let reading = Arc::new(AtomicBool::new(false));
    let answered = Arc::new(AtomicBool::new(false));
    let configuring = Arc::new(AtomicBool::new(false));
    let adapter = ScriptedAdapter::new()
        .with_config_pending({
            let configuring = Arc::clone(&configuring);
            move || configuring.load(Ordering::SeqCst)
        })
        .on_configure({
            let configuring = Arc::clone(&configuring);
            move |_| {
                configuring.store(true, Ordering::SeqCst);
                Ok(Some(request()))
            }
        })
        .with_native_rpc_pending({
            let reading = Arc::clone(&reading);
            move || reading.load(Ordering::SeqCst)
        })
        .on_read_usage({
            let reading = Arc::clone(&reading);
            move || {
                reading.store(true, Ordering::SeqCst);
                Ok(request())
            }
        })
        .on_ingest({
            let answered = Arc::clone(&answered);
            let configuring = Arc::clone(&configuring);
            move |_, _| {
                if configuring.swap(false, Ordering::SeqCst) {
                    return Err(AdapterRuntimeError::ConfigMutationRejected);
                }
                reading.store(false, Ordering::SeqCst);
                answered.store(true, Ordering::SeqCst);
                AdapterBatch::new(vec![AdapterEvent::IgnoredLate], vec![])
            }
        })
        .on_take_native_rpc_reply(move || {
            answered
                .swap(false, Ordering::SeqCst)
                .then_some(NativeRpcReply::UsageRead)
        });
    let clock: Arc<dyn crate::DriverClock> = Arc::new(SystemDriverClock);
    let mailbox = Arc::new(DriverMailbox::new().unwrap());
    let idle = CompletedActivationDriverParts {
        parts: IdleActivationParts::new(
            adapter,
            seeded.activation_journal,
            Mapper,
            ActivatedSession::for_test(
                owner.clone(),
                [0x11; 32],
                seeded.external_session,
                seeded.capabilities,
            ),
        ),
        idle_decoder: IncrementalFrameDecoder::new(),
        transport: CancelTransport {
            writes: Arc::clone(&writes),
        },
        control: NoChildProcessControl {
            zero_checks: Arc::default(),
        },
        owner: owner.clone(),
        clock: Arc::clone(&clock),
    };
    let context = FirstTurnWorkerContext {
        owner: owner.clone(),
        coordinator: SendCoordinator::new(
            Arc::new(Authority(idle_intent_snapshot(
                &owner,
                seeded.ready_projection_revision,
            ))),
            seeded.journal.clone(),
            seeded.publisher.clone(),
        ),
        journal: seeded.journal.clone(),
        publisher: seeded.publisher,
        clock,
        mailbox: Arc::clone(&mailbox),
        session_recovery: None,
        zero_sequence: std::sync::atomic::AtomicU64::new(0),
    };
    let runner = std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let exit = executor.block_on(drive(
                FirstTurnWorkerState::Idle(Box::new(idle)),
                &context,
                Weak::new(),
            ));
            if let Some(shutdown) = exit.shutdown {
                shutdown.respond(Ok(WorkerReply::Unit));
            }
        })
        .unwrap();
    let host = Arc::new(
        RuntimeHost::start(LiveRuntimeEngine::new(ProcessLivePort::new(
            owner.clone(),
            Arc::clone(&mailbox),
            Arc::new(|_| {}),
        )))
        .unwrap(),
    );
    host.activate(owner.clone()).unwrap();
    let control = std::thread::spawn({
        let host = Arc::clone(&host);
        let owner = owner.clone();
        move || {
            if settings_rejected {
                host.configure_session(ConfigIntent {
                    owner,
                    expected_config_revision: ConfigRevision::first(),
                    mutation: ConfigMutation::Mode(ConfigId::new("mode", "ask").unwrap()),
                })
                .map(|_| ())
            } else {
                host.native_rpc(NativeRpcIntent {
                    owner,
                    request: NativeRpcRequest::UsageRead,
                })
                .map(|reply| assert_eq!(reply, NativeRpcReply::UsageRead))
            }
        }
    });
    wait_until("the control never started", || {
        writes.load(Ordering::SeqCst) == 1
    });
    let deliver = |chunk: &[u8]| {
        if !chunk.is_empty() {
            mailbox.try_push_chunk(chunk.to_vec()).unwrap();
            wait_until("the reply was never taken in", || {
                mailbox.retained_usage().0.0 == 0
            });
        }
    };

    deliver(before_prepare);
    let turn = host
        .prepare_prompt(HostPromptIntent {
            command: PrepareTurnCommand {
                project_id: owner.project_id.clone(),
                project_generation: ProjectGeneration::ZERO,
                chat_id: owner.chat_id.clone(),
                session_id: owner.session_id.clone(),
                runtime_epoch: owner.runtime_epoch,
                expected_projection_revision: seeded.ready_projection_revision,
                client_intent_id: ClientIntentId::new(),
                prompt: Prompt::new("prompt", "first message").unwrap(),
                now_millis: seeded.now_millis + 3,
            },
            access_mode: SessionAccessMode::ReadOnly,
        })
        .unwrap();
    deliver(before_dispatch);
    let sent = host.dispatch_prepared(owner, turn);
    deliver(after_dispatch);

    assert_eq!(sent, Ok(HostOutcome::PromptAccepted));
    assert_eq!(
        control.join().unwrap(),
        if settings_rejected {
            Err(HostError::ConfigMutationRejected)
        } else {
            Ok(())
        }
    );
    assert_eq!(writes.load(Ordering::SeqCst), 2);
    host.shutdown(RuntimeHost::close_deadline()).unwrap();
    runner.join().unwrap();
    drop(seeded.scheduler);
    drop(seeded.journal);
    seeded.journal_task.finish();
}

#[test]
fn a_first_message_is_sent_while_a_background_read_is_unanswered() {
    first_message_survives_a_read(b"", b"", b"{\"id\":1}\n");
}

#[test]
fn a_first_message_is_sent_after_a_background_read_answers_between_prepare_and_dispatch() {
    first_message_survives_a_read(b"", b"{\"id\":1}\n", b"");
}

#[test]
fn a_first_message_is_sent_while_a_background_read_is_half_answered() {
    first_message_survives_a_read(b"", b"{\"id\"", b":1}\n");
}

#[test]
fn a_first_message_is_sent_when_a_background_read_was_half_answered_before_preparing() {
    first_message_survives_a_read(b"{\"id\"", b"", b":1}\n");
}

#[test]
fn a_first_message_is_sent_after_a_settings_change_is_rejected_between_prepare_and_dispatch() {
    first_message_survives(true, [b"", b"{\"id\":1}\n", b""]);
}
