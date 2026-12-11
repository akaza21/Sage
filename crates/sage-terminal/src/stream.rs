use std::{sync::Arc, time::Duration};

use base64::Engine;
use tokio::sync::mpsc;

use crate::{
    output::TerminalOutputBuffer,
    types::{
        MAX_PUSH_QUEUE, PUSH_COALESCE_WINDOW, TerminalEventSink, TerminalHandle,
        TerminalOutputPushEvent,
    },
};

pub(crate) fn spawn_push_stream(
    handle: TerminalHandle,
    output: TerminalOutputBuffer,
    sink: Arc<dyn TerminalEventSink>,
) {
    tokio::spawn(async move {
        run_push_pipeline(handle, output, PUSH_COALESCE_WINDOW, MAX_PUSH_QUEUE, sink).await;
    });
}

pub async fn run_push_pipeline(
    handle: TerminalHandle,
    output: TerminalOutputBuffer,
    coalesce_window: Duration,
    queue_capacity: usize,
    sink: Arc<dyn TerminalEventSink>,
) {
    let session_id = handle.id.to_string();
    let revision = handle.revision.to_string();
    let (tx, mut rx) = mpsc::channel::<TerminalOutputPushEvent>(queue_capacity.max(1));
    let emit_sink = Arc::clone(&sink);
    let emitter = async move {
        while let Some(event) = rx.recv().await {
            emit_sink.emit_output(event);
            tokio::task::yield_now().await;
        }
    };
    let producer = stream_coalesced_chunks(&session_id, &revision, output, coalesce_window, tx);
    tokio::join!(producer, emitter);
}

async fn stream_coalesced_chunks(
    session_id: &str,
    revision: &str,
    output: TerminalOutputBuffer,
    coalesce_window: Duration,
    tx: mpsc::Sender<TerminalOutputPushEvent>,
) {
    let mut changed = output.subscribe();
    let mut cursor = 0_u64;
    while !output.is_stopped() {
        // Read `exited` (Acquire) BEFORE reading the watch version so any final
        // chunk appended before `mark_exited()` (Release) is guaranteed visible
        // in `latest` before we ever decide to stop.
        let exited = output.is_exited();
        let latest = *changed.borrow_and_update();
        if latest <= cursor {
            if exited {
                break;
            }
            if changed.changed().await.is_err() || output.is_stopped() {
                break;
            }
            if !coalesce_window.is_zero() && !output.is_exited() {
                tokio::time::sleep(coalesce_window).await;
            }
            continue;
        }
        loop {
            if output.is_stopped() {
                return;
            }
            // Reserve a bounded slot before copying bytes so slow consumers
            // apply backpressure and let later bursts coalesce in OutputRing.
            let Ok(permit) = tx.reserve().await else {
                return;
            };
            let Ok(page) = output.page(cursor) else {
                return;
            };
            if page.bytes.is_empty() && !page.truncated {
                break;
            }
            let event = TerminalOutputPushEvent {
                session_id: session_id.to_owned(),
                revision: revision.to_owned(),
                cursor: cursor.to_string(),
                next_cursor: page.next_cursor.to_string(),
                bytes_base64: base64::engine::general_purpose::STANDARD.encode(page.bytes),
                truncated: page.truncated,
            };
            cursor = page.next_cursor;
            permit.send(event);
            if *changed.borrow_and_update() <= cursor {
                break;
            }
        }
    }
}
