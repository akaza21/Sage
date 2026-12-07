use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use base64::Engine;
use serde::Serialize;
use tauri::Emitter;
use tokio::sync::mpsc;

use super::*;

pub(crate) const TERMINAL_OUTPUT_EVENT: &str = "terminal:output";
/// Bounds frame emission to at most one coalesced push every <= 16 ms.
pub(crate) const PUSH_COALESCE_WINDOW: Duration = Duration::from_millis(12);
/// Bounds queued push frames per session so slow renderers exert backpressure.
pub(crate) const MAX_PUSH_QUEUE: usize = 16;

/// How long a read waits for new output before answering with none, so the
/// renderer's long poll returns well inside any IPC timeout.
const LONG_POLL: Duration = Duration::from_secs(25);

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TerminalOutputPushEvent {
    pub session_id: String,
    pub revision: String,
    pub cursor: String,
    pub next_cursor: String,
    pub bytes_base64: String,
    pub truncated: bool,
}

struct ReaderPermit(Arc<AtomicBool>);

impl ReaderPermit {
    fn acquire(busy: Arc<AtomicBool>) -> Result<Self, TerminalError> {
        busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| TerminalError::Busy)?;
        Ok(Self(busy))
    }
}

impl Drop for ReaderPermit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub(crate) fn spawn_terminal_push(
    app: tauri::AppHandle,
    handle: TerminalHandle,
    output: TerminalOutputSink,
) {
    let session_id = handle.id.0.to_string();
    let revision = handle.revision.0.to_string();
    tauri::async_runtime::spawn(async move {
        run_push_pipeline(
            &session_id,
            &revision,
            output,
            PUSH_COALESCE_WINDOW,
            MAX_PUSH_QUEUE,
            move |event| {
                let _ = app.emit_to("main", TERMINAL_OUTPUT_EVENT, &event);
            },
        )
        .await;
    });
}

async fn run_push_pipeline(
    session_id: &str,
    revision: &str,
    output: TerminalOutputSink,
    coalesce_window: Duration,
    queue_capacity: usize,
    mut emit: impl FnMut(TerminalOutputPushEvent) + Send,
) {
    let (tx, mut rx) = mpsc::channel::<TerminalOutputPushEvent>(queue_capacity);
    let emitter = async move {
        while let Some(event) = rx.recv().await {
            emit(event);
            tokio::task::yield_now().await;
        }
    };
    let producer = stream_coalesced_chunks(session_id, revision, output, coalesce_window, tx);
    tokio::join!(producer, emitter);
}

async fn stream_coalesced_chunks(
    session_id: &str,
    revision: &str,
    output: TerminalOutputSink,
    coalesce_window: Duration,
    tx: mpsc::Sender<TerminalOutputPushEvent>,
) {
    let mut changed = output.subscribe();
    let mut cursor = 0_u64;
    while !output.is_stopped() {
        let latest = *changed.borrow();
        if latest <= cursor {
            if changed.changed().await.is_err() || output.is_stopped() {
                break;
            }
            if !coalesce_window.is_zero() {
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
            if *changed.borrow() <= cursor {
                break;
            }
        }
    }
}

impl TerminalSessionPort {
    #[cfg(test)]
    pub(crate) async fn read_output(
        &self,
        authority: &TerminalAuthority<'_>,
        scope: &TerminalScope,
        handle: TerminalHandle,
        cursor: u64,
    ) -> Result<TerminalOutputPage, TerminalError> {
        self.read_output_with_wait(authority, scope, handle, cursor, true)
            .await
    }

    pub(crate) async fn read_output_with_wait(
        &self,
        authority: &TerminalAuthority<'_>,
        scope: &TerminalScope,
        handle: TerminalHandle,
        cursor: u64,
        wait: bool,
    ) -> Result<TerminalOutputPage, TerminalError> {
        let (output, busy) = self.checked_output(authority, scope, handle).await?;
        let _permit = ReaderPermit::acquire(busy)?;
        let mut changed = output.subscribe();
        let first = output.page(cursor)?;
        if !wait || !first.bytes.is_empty() || first.truncated {
            return Ok(first);
        }
        let _ = tokio::time::timeout(LONG_POLL, changed.changed()).await;
        let (current, _) = self.checked_output(authority, scope, handle).await?;
        current.page(cursor)
    }

    async fn checked_output(
        &self,
        authority: &TerminalAuthority<'_>,
        scope: &TerminalScope,
        handle: TerminalHandle,
    ) -> Result<(TerminalOutputSink, Arc<AtomicBool>), TerminalError> {
        let _context = authority
            .0
            .lock_active_project(&scope.project, scope.generation)
            .await
            .map_err(|_| TerminalError::InvalidScope)?;
        let sessions = self.sessions.lock().map_err(|_| TerminalError::Backend)?;
        let session = sessions
            .get(&handle.id)
            .ok_or(TerminalError::UnknownSession)?;
        if session.scope != *scope || session.revision != handle.revision {
            return Err(TerminalError::InvalidScope);
        }
        Ok((session.output.clone(), Arc::clone(&session.reader_busy)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[tokio::test]
    async fn push_stream_coalesces_bursts_within_frame_window_and_closes_cleanly() {
        let sink = TerminalOutputSink::new();
        let sink_writer = sink.clone();
        let captured = Arc::new(Mutex::new(Vec::<TerminalOutputPushEvent>::new()));
        let captured_emit = Arc::clone(&captured);

        let task = tokio::spawn(async move {
            let (tx, mut rx) = mpsc::channel(MAX_PUSH_QUEUE);
            let consumer = tokio::spawn(async move {
                while let Some(event) = rx.recv().await {
                    captured_emit.lock().unwrap().push(event);
                }
            });
            stream_coalesced_chunks("sess-1", "1", sink, PUSH_COALESCE_WINDOW, tx).await;
            let _ = consumer.await;
        });

        sink_writer.append(b"hello ").unwrap();
        sink_writer.append(b"world!").unwrap();
        tokio::time::sleep(Duration::from_millis(35)).await;
        sink_writer.stop();
        task.await.unwrap();

        let events = captured.lock().unwrap().clone();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].cursor, "0");
        assert_eq!(events[0].next_cursor, "12");
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&events[0].bytes_base64)
            .unwrap();
        assert_eq!(decoded, b"hello world!");
    }

    #[tokio::test]
    async fn push_queue_exerts_backpressure_and_preserves_cursor_continuity() {
        let sink = TerminalOutputSink::new();
        let (tx, mut rx) = mpsc::channel(2);
        let worker = {
            let sink = sink.clone();
            tokio::spawn(async move {
                stream_coalesced_chunks("sess-2", "1", sink, Duration::from_millis(1), tx).await;
            })
        };

        for chunk in [b"A".as_slice(), b"B", b"C", b"D", b"E", b"F"] {
            sink.append(chunk).unwrap();
            tokio::time::sleep(Duration::from_millis(3)).await;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        sink.stop();

        let mut reassembled = Vec::new();
        let mut expected_cursor = 0_u64;
        while let Some(ev) = rx.recv().await {
            assert_eq!(ev.cursor, expected_cursor.to_string());
            expected_cursor = ev.next_cursor.parse().unwrap();
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(&ev.bytes_base64)
                .unwrap();
            reassembled.extend_from_slice(&bytes);
        }
        worker.await.unwrap();
        assert_eq!(reassembled, b"ABCDEF");
    }
}
