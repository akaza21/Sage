//! Black-box contracts for daemon queue coalescing/shedding, GPUI event batching,
//! and direct `WorkbenchState` streaming text delta application + reconciliation.
//!
//! Contracts locked in:
//! 1. `EventRingBuffer` excludes `ChatStreamDelta`; `ClientEventQueue` coalesces contiguous
//!    deltas, drops >16 KiB deltas, and sheds queued deltas to `HostEvent::Resync` on overflow.
//! 2. `coalesce_runtime_events` merges contiguous deltas, drops deltas before same-host
//!    `Resync`, and preserves `text_delta_only = false` across mixed bursts.
//! 3. `WorkbenchState` applies `AssistantText`/`ThoughtSummary` deltas in-place with 0
//!    `LoadChatPage` reloads on matching `text_delta_only: true`, ignores hidden/inactive
//!    deltas, and fails closed into authoritative `LoadChatPage` on mismatch or settle.

mod chat_turns;
mod project_with_chat;

use std::time::{Duration, Instant};

use gpui::{AppContext as _, Entity, TestAppContext};
use project_with_chat::ProjectWithChat;
use sage_acp_protocol::{
    contract::{EntityRevision, ProjectionRevision, SafeText},
    lifecycle::{ItemLifecycle, TurnState},
};
use sage_acp_store::{AcpChatPage, ItemContent, TextRole};
use sage_gpui_core::{
    runtime::{RuntimeEvent, coalesce_runtime_events},
    state::{LoadedChat, WorkbenchState},
};
use sage_host::daemon_queue::{ClientEventQueue, EventRingBuffer, MAX_CLIENT_EVENTS};
use sage_host_protocol::{
    event::{
        ChatStreamDelta, ChatStreamDeltaKind, HostEvent, HostEventEnvelope, MAX_STREAM_DELTA_BYTES,
        SequencedHostEvent,
    },
    id::{HostId, HostInstanceId},
};
use uuid::Uuid;

fn delta(
    target: (&str, &str, &str, &str),
    kind: ChatStreamDeltaKind,
    revs: (u64, u64, u64),
    base_len: Option<u32>,
    text: &str,
) -> ChatStreamDelta {
    ChatStreamDelta {
        project_id: target.0.into(),
        chat_id: target.1.into(),
        turn_id: target.2.into(),
        item_id: target.3.into(),
        delta_kind: kind,
        base_revision: revs.0,
        item_revision: revs.1,
        projection_revision: revs.2,
        base_byte_len: base_len,
        delta_text: text.into(),
    }
}

fn proj(project_id: &str, chat_id: &str, rev: u64, text_delta_only: bool) -> HostEvent {
    HostEvent::ProjectionChanged {
        project_id: project_id.into(),
        chat_id: chat_id.into(),
        projection_revision: Some(rev),
        text_delta_only,
    }
}

#[test]
fn daemon_queue_and_event_batch_delta_coalescing_contracts() {
    let log_id = Uuid::new_v4();
    let seq_d = |item: &str, revs, len, txt: &str| SequencedHostEvent {
        event_log_id: log_id,
        seq: 0,
        event: HostEvent::ChatStreamDelta(delta(
            ("p1", "c1", "t1", item),
            ChatStreamDeltaKind::AssistantText,
            revs,
            len,
            txt,
        )),
    };

    // Ring buffer excludes ChatStreamDelta; ClientEventQueue merges & drops >16 KiB chunks.
    let mut ring = EventRingBuffer::starting_at(4);
    ring.push(seq_d("i1", (0, 1, 5), Some(2), "hi"));
    assert_eq!(
        (ring.latest_seq(), ring.replay_from(4)),
        (4, Some(Vec::new()))
    );

    let mut q = ClientEventQueue::new(log_id);
    q.push(seq_d("i1", (0, 1, 5), Some(5), " world"));
    q.push(seq_d("i1", (1, 2, 6), Some(11), "!"));
    q.push(seq_d(
        "i1",
        (2, 3, 7),
        Some(12),
        &"z".repeat(MAX_STREAM_DELTA_BYTES + 1),
    ));
    let merged = q.pop().unwrap();
    assert!(matches!(
        merged.event,
        HostEvent::ChatStreamDelta(d) if merged.seq == 0 && d.delta_text == " world!" && d.item_revision == 2
    ));
    assert!(q.pop().is_none());

    // Overflow sheds coalescable deltas to Resync while keeping non-coalescable Toast.
    q.push(SequencedHostEvent {
        event_log_id: log_id,
        seq: 10,
        event: HostEvent::Toast {
            message: "keep".into(),
            is_error: false,
        },
    });
    for i in 0..=(MAX_CLIENT_EVENTS + 4) {
        q.push(seq_d(&format!("item-{i}"), (0, 1, 11), Some(1), "a"));
    }
    assert!(matches!(q.pop().unwrap().event, HostEvent::Toast { .. }));
    assert!(matches!(q.pop().unwrap().event, HostEvent::Resync));
    assert!(q.pop().is_none());

    // GPUI event batching merges contiguous deltas, preserves non-delta ProjectionChanged, drops before Resync.
    let host = HostId::Remote(HostInstanceId::new());
    let wrap = |event| {
        RuntimeEvent::Host(HostEventEnvelope {
            host_id: host,
            event,
        })
    };
    let batch = coalesce_runtime_events(vec![
        wrap(HostEvent::ChatStreamDelta(delta(
            ("p1", "c1", "t1", "i1"),
            ChatStreamDeltaKind::AssistantText,
            (0, 1, 5),
            Some(5),
            " wor",
        ))),
        wrap(proj("p1", "c1", 5, true)),
        wrap(HostEvent::ChatStreamDelta(delta(
            ("p1", "c1", "t1", "i1"),
            ChatStreamDeltaKind::AssistantText,
            (1, 2, 6),
            Some(9),
            "ld!",
        ))),
        wrap(proj("p1", "c1", 6, true)),
    ]);
    assert_eq!(batch.len(), 2);
    assert!(
        matches!(&batch[0], RuntimeEvent::Host(HostEventEnvelope { event: HostEvent::ChatStreamDelta(d), .. }) if d.delta_text == " world!")
    );
    assert!(matches!(
        &batch[1],
        RuntimeEvent::Host(HostEventEnvelope {
            event: HostEvent::ProjectionChanged {
                projection_revision: Some(6),
                text_delta_only: true,
                ..
            },
            ..
        })
    ));

    let mixed = coalesce_runtime_events(vec![
        wrap(proj("p1", "c1", 7, false)),
        wrap(proj("p1", "c1", 8, true)),
    ]);
    assert!(matches!(
        mixed.as_slice(),
        [RuntimeEvent::Host(HostEventEnvelope {
            event: HostEvent::ProjectionChanged {
                projection_revision: Some(8),
                text_delta_only: false,
                ..
            },
            ..
        })]
    ));

    let resynced = coalesce_runtime_events(vec![
        wrap(HostEvent::ChatStreamDelta(delta(
            ("p1", "c1", "t1", "i1"),
            ChatStreamDeltaKind::AssistantText,
            (0, 1, 9),
            Some(1),
            "drop",
        ))),
        wrap(HostEvent::Resync),
    ]);
    assert!(matches!(
        resynced.as_slice(),
        [RuntimeEvent::Host(HostEventEnvelope {
            event: HostEvent::Resync,
            ..
        })]
    ));
}

fn live_streaming_loaded(base: &AcpChatPage) -> LoadedChat {
    let mut page = base.clone();
    page.projection_revision = ProjectionRevision::new(5).unwrap();
    let mut turn = chat_turns::turn(
        &page,
        1,
        TurnState::Running,
        vec![
            (
                None,
                ItemContent::Text {
                    role: TextRole::Assistant,
                    text: SafeText::new("text", "Hello").unwrap(),
                    phase: None,
                },
            ),
            (
                None,
                ItemContent::ThoughtSummary {
                    summary: SafeText::new("summary", "Plan").unwrap(),
                    duration_ms: None,
                    estimated_tokens: None,
                },
            ),
        ],
    );
    for item in turn.items.as_mut_slice() {
        (item.lifecycle, item.revision, item.terminal_at) =
            (ItemLifecycle::Streaming, EntityRevision::ZERO, None);
    }
    chat_turns::loaded(page, vec![turn])
}

fn wait_for(
    cx: &mut TestAppContext,
    state: &Entity<WorkbenchState>,
    pred: impl Fn(&WorkbenchState) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        cx.executor().advance_clock(Duration::from_millis(60));
        cx.run_until_parked();
        if state.read_with(cx, |s, _| pred(s)) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for WorkbenchState"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui::test]
fn gpui_workbench_applies_deltas_skips_reload_and_reconciles_fail_closed(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let ProjectWithChat {
        folder: _f,
        runtime,
        project,
        chat,
    } = ProjectWithChat::new();
    let base_page = runtime.load_chat_page(&project.id, &chat).unwrap();
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));

    let mount_live = |cx: &mut TestAppContext| {
        let loaded = live_streaming_loaded(&base_page);
        let turn = &loaded.page.turns.as_slice()[0];
        let ids = (
            turn.id.as_str().to_owned(),
            turn.items.as_slice()[0].id.as_str().to_owned(),
            turn.items.as_slice()[1].id.as_str().to_owned(),
        );
        state.update(cx, |s, _| {
            s.active_project = Some(project.clone());
            s.active_chat_id = Some(chat.clone());
            s.chat_pages.insert(chat.clone(), loaded);
        });
        ids
    };

    let (tid, text_id, thought_id) = mount_live(cx);
    let (active, inactive) = (HostId::Local, HostId::Remote(HostInstanceId::new()));
    let wrap = |host_id, event| RuntimeEvent::Host(HostEventEnvelope { host_id, event });
    let batch = coalesce_runtime_events(vec![
        wrap(
            active,
            HostEvent::ChatStreamDelta(delta(
                (&project.id, &chat, &tid, &text_id),
                ChatStreamDeltaKind::AssistantText,
                (0, 1, 6),
                Some(5),
                " world",
            )),
        ),
        wrap(
            active,
            HostEvent::ChatStreamDelta(delta(
                (&project.id, &chat, &tid, &text_id),
                ChatStreamDeltaKind::AssistantText,
                (1, 2, 7),
                Some(11),
                "!",
            )),
        ),
        wrap(
            active,
            HostEvent::ChatStreamDelta(delta(
                (&project.id, &chat, &tid, &thought_id),
                ChatStreamDeltaKind::ThoughtSummary,
                (0, 1, 7),
                Some(4),
                " now",
            )),
        ),
        wrap(active, proj(&project.id, &chat, 7, true)),
        wrap(
            active,
            HostEvent::ChatStreamDelta(delta(
                (&project.id, "chat-hidden", &tid, &text_id),
                ChatStreamDeltaKind::AssistantText,
                (0, 1, 8),
                Some(5),
                " nope",
            )),
        ),
        wrap(
            inactive,
            HostEvent::ChatStreamDelta(delta(
                (&project.id, &chat, &tid, &text_id),
                ChatStreamDeltaKind::AssistantText,
                (2, 3, 8),
                Some(12),
                " wrong",
            )),
        ),
    ]);
    state.update(cx, |s, cx| s.handle_runtime_events(batch, cx));
    cx.run_until_parked();
    state.read_with(cx, |s, _| {
        let loaded = s.chat_pages.get(&chat).unwrap();
        assert_eq!((loaded.page.projection_revision.get(), loaded.view.projection_revision.get()), (7, 7));
        let items = loaded.page.turns.as_slice()[0].items.as_slice();
        assert!(matches!(&items[0].content, ItemContent::Text { text, .. } if text.as_str() == "Hello world!" && items[0].revision.get() == 2));
        assert!(matches!(&items[1].content, ItemContent::ThoughtSummary { summary, .. } if summary.as_str() == "Plan now" && items[1].revision.get() == 1));
    });

    // Revision mismatch, byte-length mismatch, and turn settle all fail closed into LoadChatPage.
    let fallbacks = [
        HostEvent::ChatStreamDelta(delta(
            (&project.id, &chat, &tid, &text_id),
            ChatStreamDeltaKind::AssistantText,
            (99, 100, 8),
            Some(5),
            " dup",
        )),
        HostEvent::ChatStreamDelta(delta(
            (&project.id, &chat, &tid, &text_id),
            ChatStreamDeltaKind::AssistantText,
            (0, 1, 8),
            Some(999),
            " bad",
        )),
        proj(&project.id, &chat, 8, false),
    ];
    for ev in fallbacks {
        let _ = mount_live(cx);
        state.update(cx, |s, cx| {
            s.handle_runtime_events(vec![wrap(active, ev)], cx)
        });
        wait_for(cx, &state, |s| {
            s.chat_pages
                .get(&chat)
                .is_some_and(|l| l.page.turns.is_empty())
        });
    }
    runtime.shutdown_background_workers();
}
