//! Black-box contracts for 0.5-RTT host chat streaming text deltas.
//!
//! Contracts locked in:
//! 1. Hidden/unsubscribed chats capture zero deltas; subscribed chats extract bounded suffix
//!    deltas (`AssistantText` & `ThoughtSummary`, `text_delta_only = true`) and fall back
//!    (`text_delta_only = false`, 0 deltas) on rev 0, non-prefix rewrites, >16 KiB bursts,
//!    and terminal turn commits.
//! 2. `ProjectionNotifier` coalescing retains `text_delta_only = false` across mixed bursts
//!    and delivers `publish_stream_delta`; `LocalHostEngine` assigns `seq == 0` to
//!    `ChatStreamDelta` and monotonic `seq > 0` to `ProjectionChanged`.

use std::sync::{Arc, Mutex};

use sage_acp_core::{
    ActiveTurnIntent, ProjectionChangedV1, Prompt, PumpIntent,
    visibility::{has_stream_delta_subscriber, set_client_stream_delta_capable},
};
use sage_acp_protocol::{
    contract::{
        ClientIntentId, EntityRevision, ProjectGeneration, ProjectionRevision, RuntimeEpoch,
        SafeText, SageAgentSessionId, SageChatId, SageItemId, SageProjectId, SageTurnId,
    },
    intent::{BindingId, ExternalId, NormalizedPayload},
    lifecycle::{ItemLifecycle, TurnState},
    scheduler::RuntimeOwner,
};
use sage_acp_runtime::{
    AdapterBatchJournal, DurableAdapterEvent, JournalHandle, NotificationSink,
    NotificationSinkFuture, ProjectionNotifier, SqliteAdapterBatchJournal, StreamTextDelta,
    StreamTextDeltaKind, TurnNotice, TurnScope,
};
use sage_acp_store::{
    ActivateSessionCommand, CompleteActivationCommand, DatabaseAcpStore, EncodedItemPayload,
    PrepareTurnCommand, PrepareTurnStore as _, StartSessionCommand, TurnMutationCommand,
    activate_session, begin_send, complete_activation, start_session,
};
use sage_core::time::now_millis;
use sage_host_protocol::{
    event::{ChatStreamDelta, ChatStreamDeltaKind, HostEvent, MAX_STREAM_DELTA_BYTES},
    id::RemoteServerKind,
    rpc::HostRequest,
};
use sage_host_runtime::{HostRunMode, LocalHostEngine};
use sage_test_support::TestTempDir;
use tokio::sync::Notify;
use uuid::Uuid;

struct ClientGuard(Arc<LocalHostEngine>, String);
impl Drop for ClientGuard {
    fn drop(&mut self) {
        self.0.disconnect_client(&self.1);
    }
}

fn open_daemon(dir: &TestTempDir) -> (Arc<LocalHostEngine>, String, String) {
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let mode = HostRunMode::Daemon {
        idle_exit_secs: 0,
        started_by_us: false,
        server_kind: RemoteServerKind::Daemon,
    };
    let engine = Arc::new(LocalHostEngine::open_in(dir.join("profile"), mode).unwrap());
    let pid = engine.create_project(&repo).unwrap().project.unwrap().id;
    let cid = engine.create_chat(&pid).unwrap();
    (engine, pid, cid)
}

fn seed_turn(
    eng: &LocalHostEngine,
    pid: &str,
    cid: &str,
) -> (RuntimeOwner, SageTurnId, ExternalId) {
    let (p, c, now, bd) = (
        SageProjectId::parse(pid).unwrap(),
        SageChatId::parse(cid).unwrap(),
        now_millis(),
        "31".repeat(32),
    );
    let ext = ExternalId::new("session", "ext-delta").unwrap();
    let rev = eng.load_chat_page(pid, cid).unwrap().projection_revision;
    let owner = {
        let mut conn = eng.database().write_connection().unwrap();
        let s = start_session(
            &mut conn,
            StartSessionCommand {
                project_id: p.clone(),
                chat_id: c.clone(),
                expected_projection_revision: rev,
                client_intent_id: ClientIntentId::new(),
                binding_id: BindingId::new("bindingId", "test").unwrap(),
                binding_digest: bd.clone(),
                harness_version: None,
                model_id: None,
                now_millis: now,
            },
        )
        .unwrap();
        let o = RuntimeOwner {
            project_id: p,
            chat_id: c,
            session_id: s.session_id,
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        };
        let _ = activate_session(
            &mut conn,
            ActivateSessionCommand {
                owner: o.clone(),
                expected_projection_revision: s.projection_revision,
                client_intent_id: ClientIntentId::new(),
                artifact_digest: "32".repeat(32),
                now_millis: now,
            },
        )
        .unwrap();
        let caps =
            serde_json::to_string(&sage_acp_core::test_support::default_capabilities()).unwrap();
        complete_activation(
            &mut conn,
            CompleteActivationCommand {
                owner: o.clone(),
                binding_digest: bd,
                artifact_digest: "32".repeat(32),
                external_session_id: ext.clone(),
                capabilities_json: caps,
                now_millis: now,
            },
        )
        .unwrap();
        o
    };
    let expected = eng.load_chat_page(pid, cid).unwrap().projection_revision;
    let prepared = eng
        .database()
        .acp_prepare_turn(PrepareTurnCommand {
            owner: owner.clone(),
            project_generation: ProjectGeneration::ZERO,
            expected_projection_revision: expected,
            client_intent_id: ClientIntentId::new(),
            prompt: Prompt::new("prompt", "hi").unwrap(),
            now_millis: now,
        })
        .unwrap();
    let mut conn = eng.database().write_connection().unwrap();
    begin_send(
        &mut conn,
        TurnMutationCommand {
            owner: owner.clone(),
            turn_id: prepared.turn_id.clone(),
            expected_revision: prepared.turn_revision,
            now_millis: now,
        },
    )
    .unwrap();
    (owner, prepared.turn_id, ext)
}

fn item_ev(
    scope: &TurnScope,
    ext: &str,
    payload: NormalizedPayload,
) -> (DurableAdapterEvent, usize) {
    let enc = EncodedItemPayload::encode(&payload).unwrap();
    let (bytes, digest) = (enc.len().max(1), enc.digest().to_owned());
    let ev = DurableAdapterEvent::Item {
        scope: scope.clone(),
        external_item_id: ExternalId::new("item", ext).unwrap(),
        lifecycle: ItemLifecycle::Streaming,
        tool_state: None,
        payload,
        payload_digest: digest,
        encoded_payload: Some(enc),
        now_millis: now_millis(),
    };
    (ev, bytes)
}

#[tokio::test]
async fn visibility_scoping_and_journal_suffix_delta_extraction_contract() {
    let dir = TestTempDir::new("sage-delta-journal");
    let (engine, pid, cid) = open_daemon(&dir);
    let hidden = engine.create_chat(&pid).unwrap();
    let (owner, turn_id, ext) = seed_turn(&engine, &pid, &cid);
    let scope = TurnScope {
        owner: owner.clone(),
        turn_id: turn_id.clone(),
        binding_digest: "31".repeat(32),
    };
    let (handle, runner) = JournalHandle::new(DatabaseAcpStore::new(engine.database().clone()));
    let thread = std::thread::spawn(move || runner.run_blocking());
    let mut journal = SqliteAdapterBatchJournal::new(
        handle.clone(),
        PumpIntent {
            binding_digest: [0x31; 32],
            owner,
            external_session_id: ext,
            active_turn: ActiveTurnIntent::store_minted(turn_id).unwrap(),
        },
    );

    // Unsubscribed chat captures zero deltas.
    let txt = |s: &str| NormalizedPayload::Text {
        text: SafeText::new("text", s).unwrap(),
        phase: None,
    };
    let (ev, b) = item_ev(&scope, "unsub", txt("before"));
    let r = journal.commit(vec![ev], b).await.unwrap();
    assert!(
        !has_stream_delta_subscriber(&cid) && r.stream_deltas().is_empty() && !r.text_delta_only()
    );

    // Capable Client A shows `cid`; legacy Client B shows `hidden`.
    let (ca, cb) = (
        format!("ca-{}", Uuid::new_v4()),
        format!("cb-{}", Uuid::new_v4()),
    );
    let (_ga, _gb) = (
        ClientGuard(Arc::clone(&engine), ca.clone()),
        ClientGuard(Arc::clone(&engine), cb.clone()),
    );
    set_client_stream_delta_capable(&ca, true);
    set_client_stream_delta_capable(&cb, false);
    for (client, chat) in [(&ca, &cid), (&cb, &hidden)] {
        engine
            .dispatch(
                client,
                HostRequest::SetShownChats {
                    chat_ids: vec![chat.clone()],
                },
            )
            .await
            .unwrap();
    }
    assert!(has_stream_delta_subscriber(&cid) && !has_stream_delta_subscriber(&hidden));

    // Table-driven streaming lifecycle: rev 0 seed, valid suffix, ThoughtSummary, non-prefix, >16 KiB.
    let huge = format!("Rewrite{}", "x".repeat(MAX_STREAM_DELTA_BYTES + 1));
    let thought = |s: &str| NormalizedPayload::ThoughtSummary {
        summary: SafeText::new("summary", s).unwrap(),
        duration_ms: None,
        estimated_tokens: None,
    };
    let cases = [
        ("m1", txt("Hello"), None),
        (
            "m1",
            txt("Hello world"),
            Some((StreamTextDeltaKind::AssistantText, 0, 1, Some(5), " world")),
        ),
        ("t1", thought("Think"), None),
        (
            "t1",
            thought("Think deep"),
            Some((StreamTextDeltaKind::ThoughtSummary, 0, 1, Some(5), " deep")),
        ),
        ("m1", txt("Rewrite"), None),
        ("m1", txt(&huge), None),
    ];
    for (ext_id, payload, expected) in cases {
        let (ev, b) = item_ev(&scope, ext_id, payload);
        let r = journal.commit(vec![ev], b).await.unwrap();
        match expected {
            None => assert!(r.stream_deltas().is_empty() && !r.text_delta_only()),
            Some((kind, base_rev, item_rev, base_len, suffix)) => {
                assert!(r.text_delta_only() && r.stream_deltas().len() == 1);
                let d = &r.stream_deltas()[0];
                assert_eq!(
                    (
                        d.kind,
                        d.base_revision.get(),
                        d.item_revision.get(),
                        d.base_byte_len,
                        d.delta_text.as_str()
                    ),
                    (kind, base_rev, item_rev, base_len, suffix)
                );
            }
        }
    }

    // Terminal turn clears baselines and forces authoritative reload.
    let turn_ev = |state| DurableAdapterEvent::Turn {
        scope: scope.clone(),
        state,
        native_turn_id: None,
        now_millis: now_millis(),
    };
    let rt = journal
        .commit(
            vec![turn_ev(TurnState::Running), turn_ev(TurnState::Completed)],
            128,
        )
        .await
        .unwrap();
    assert!(rt.stream_deltas().is_empty() && !rt.text_delta_only());

    handle.shutdown();
    thread.join().unwrap();
    drop(_ga);
    assert!(!has_stream_delta_subscriber(&cid));
}

#[derive(Default)]
struct RecordingSink {
    published: Mutex<Vec<(u64, bool)>>,
    deltas: Mutex<Vec<StreamTextDelta>>,
    first_started: Notify,
    release_first: Notify,
    done: Notify,
}

impl NotificationSink for RecordingSink {
    fn observe_stream_delta(&self, delta: StreamTextDelta) {
        self.deltas.lock().unwrap().push(delta);
    }
    fn publish<'a>(&'a self, event: ProjectionChangedV1) -> NotificationSinkFuture<'a> {
        self.publish_with_delta_hint(event, false)
    }
    fn publish_with_delta_hint<'a>(
        &'a self,
        event: ProjectionChangedV1,
        delta_only: bool,
    ) -> NotificationSinkFuture<'a> {
        let rev = event.projection_revision.get();
        Box::pin(async move {
            if rev == 1 {
                self.first_started.notify_one();
                self.release_first.notified().await;
            }
            self.published.lock().unwrap().push((rev, delta_only));
            if rev == 3 {
                self.done.notify_one();
            }
            Ok(())
        })
    }
}

#[tokio::test]
async fn notifier_coalescing_and_engine_zero_seq_invariant_contract() {
    let sink = Arc::new(RecordingSink::default());
    let notifier = ProjectionNotifier::start_with(sink.clone(), tokio::spawn);
    let (pid, cid, sid) = (
        SageProjectId::parse("proj-1").unwrap(),
        SageChatId::parse("chat-1").unwrap(),
        SageAgentSessionId::parse("sess-1").unwrap(),
    );
    let ev = |rev| ProjectionChangedV1 {
        project_id: pid.clone(),
        chat_id: cid.clone(),
        session_id: sid.clone(),
        projection_revision: ProjectionRevision::new(rev).unwrap(),
        child_projection_epoch: 0,
    };
    notifier
        .publish_committed_with_delta_hint(ev(1), TurnNotice::None, true)
        .unwrap();
    sink.first_started.notified().await;
    notifier
        .publish_committed_with_delta_hint(ev(2), TurnNotice::None, false)
        .unwrap();
    notifier.publish_stream_delta(StreamTextDelta {
        project_id: pid.clone(),
        chat_id: cid.clone(),
        turn_id: SageTurnId::parse("turn-1").unwrap(),
        item_id: SageItemId::parse("item-1").unwrap(),
        kind: StreamTextDeltaKind::AssistantText,
        base_revision: EntityRevision::ZERO,
        item_revision: EntityRevision::new(1).unwrap(),
        projection_revision: ProjectionRevision::new(3).unwrap(),
        base_byte_len: Some(2),
        delta_text: "ok".into(),
    });
    notifier
        .publish_committed_with_delta_hint(ev(3), TurnNotice::None, true)
        .unwrap();
    sink.release_first.notify_one();
    sink.done.notified().await;
    assert_eq!(*sink.published.lock().unwrap(), vec![(1, true), (3, false)]);
    assert_eq!(sink.deltas.lock().unwrap().len(), 1);

    let dir = TestTempDir::new("sage-delta-seq0");
    let (engine, project_id, chat_id) = open_daemon(&dir);
    let mut rx = engine.subscribe();
    let before = engine.event_seq();
    engine.emit(HostEvent::ChatStreamDelta(ChatStreamDelta {
        project_id: project_id.clone(),
        chat_id: chat_id.clone(),
        turn_id: "t1".into(),
        item_id: "i1".into(),
        delta_kind: ChatStreamDeltaKind::AssistantText,
        base_revision: 0,
        item_revision: 1,
        projection_revision: 2,
        base_byte_len: Some(5),
        delta_text: " world".into(),
    }));
    assert_eq!(engine.event_seq(), before);
    engine.emit(HostEvent::ProjectionChanged {
        project_id,
        chat_id,
        projection_revision: Some(2),
        text_delta_only: true,
    });
    let (first, second) = (rx.recv().await.unwrap(), rx.recv().await.unwrap());
    assert_eq!((first.seq, second.seq), (0, before + 1));
    assert!(matches!(first.event, HostEvent::ChatStreamDelta(_)));
    assert!(matches!(
        second.event,
        HostEvent::ProjectionChanged {
            projection_revision: Some(2),
            text_delta_only: true,
            ..
        }
    ));
}
