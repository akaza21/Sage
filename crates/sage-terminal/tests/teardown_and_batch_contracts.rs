//! Black-box teardown and remote batch-input contracts for `sage-terminal` (#1438, #1417).
//!
//! Contracts locked in:
//! 1. `TerminalOutputBuffer::stop()` releases buffered scrollback bytes to 0 and ignores late appends.
//! 2. `release_exited_session`, `reap_exited_sessions`, and `retain_projects` tear down only exited
//!    or unowned shells and release all buffered bytes while leaving live owner sessions intact.
//! 3. `write_input_batch` / `split_input_chunks` deliver ordered <=64 KiB UTF-8/bracketed-paste
//!    payloads in <=`INPUT_BYTES` slices without splitting UTF-8 codepoints, and reject oversize input.

mod common;

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use common::TestAuthority;
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_terminal::{
    INPUT_BYTES, MAX_COLUMNS, MAX_REMOTE_WRITE_BATCH_BYTES, MAX_ROWS, OUTPUT_CHUNK_BYTES,
    TerminalDimensions, TerminalError, TerminalOutputBuffer, TerminalSessionPort,
    split_input_chunks,
};
use sage_test_support::{temp_dir::TestTempDir, test_wait::HANG_GUARD};

#[test]
fn output_stop_releases_scrollback_and_chunking_preserves_utf8_boundaries() {
    let buffer = TerminalOutputBuffer::new();
    for _ in 0..8 {
        buffer.append(&vec![b'a'; OUTPUT_CHUNK_BYTES]).unwrap();
    }
    assert_eq!(buffer.buffered_bytes(), 8 * OUTPUT_CHUNK_BYTES);
    buffer.stop();
    assert!(buffer.is_stopped());
    assert_eq!(buffer.buffered_bytes(), 0);
    // Late appends after teardown never regrow the released ring.
    buffer.append(b"late output").unwrap();
    assert_eq!(buffer.buffered_bytes(), 0);

    // Table-driven dimensions validation.
    for (cols, rows, ok) in [
        (80, 24, true),
        (MAX_COLUMNS, MAX_ROWS, true),
        (0, 24, false),
        (80, 0, false),
        (MAX_COLUMNS + 1, 24, false),
        (80, MAX_ROWS + 1, false),
    ] {
        assert_eq!(TerminalDimensions::new(cols, rows).is_ok(), ok);
    }

    // Multi-byte UTF-8 straddling the 4096-byte boundary must never split a codepoint.
    let mut payload = vec![b'x'; INPUT_BYTES - 2];
    payload.extend_from_slice("🚀🔥🎉".as_bytes());
    payload.extend_from_slice(&vec![b'y'; INPUT_BYTES]);
    let chunks: Vec<&[u8]> = split_input_chunks(&payload, INPUT_BYTES).collect();
    assert!(chunks.len() >= 2);
    for chunk in &chunks {
        assert!(chunk.len() <= INPUT_BYTES);
        assert!(
            std::str::from_utf8(chunk).is_ok(),
            "chunk split a UTF-8 codepoint"
        );
    }
    let reassembled: Vec<u8> = chunks.into_iter().flatten().copied().collect();
    assert_eq!(reassembled, payload);

    // Raw non-UTF-8 control bytes still make forward progress and reassemble identically.
    let raw = vec![0x80u8; INPUT_BYTES + 17];
    let raw_chunks: Vec<&[u8]> = split_input_chunks(&raw, INPUT_BYTES).collect();
    assert_eq!(
        raw_chunks.iter().map(|c| c.len()).collect::<Vec<_>>(),
        vec![INPUT_BYTES, 17]
    );
}

#[tokio::test]
async fn exited_shell_reaping_owner_isolation_and_batched_input_contracts() {
    let temp = TestTempDir::new("sage-terminal-teardown");
    let chat = SageChatId::new();
    let auth_a = TestAuthority::new(temp.path().to_path_buf(), chat.clone());
    let mut auth_b = TestAuthority::new(temp.path().to_path_buf(), chat.clone());
    auth_b.project = SageProjectId::parse("project-b").unwrap();

    let scope_a = auth_a.scope(Some(chat.clone()));
    let scope_b = auth_b.scope(None);
    let port = TerminalSessionPort::desktop();

    let running = port.create(&auth_a, &scope_a, 80, 24, None).await.unwrap();
    let exiting = port.create(&auth_a, &scope_a, 80, 24, None).await.unwrap();
    let other_proj = port.create(&auth_b, &scope_b, 80, 24, None).await.unwrap();
    assert_eq!(port.session_count_for_project(&auth_a.project).unwrap(), 2);
    assert_eq!(port.session_count_for_project(&auth_b.project).unwrap(), 1);

    // Oversize & empty batches fail closed without disrupting the running shell.
    assert_eq!(
        port.write_input_batch(&auth_a, &scope_a, running.handle, b"")
            .await,
        Err(TerminalError::InvalidInput)
    );
    assert_eq!(
        port.write_input_batch(
            &auth_a,
            &scope_a,
            running.handle,
            &vec![b'a'; MAX_REMOTE_WRITE_BATCH_BYTES + 1],
        )
        .await,
        Err(TerminalError::InvalidInput)
    );

    // Multi-chunk batch (> INPUT_BYTES) with UTF-8 succeeds in order on the live shell.
    let marker_file = temp.path().join("batch_ok.txt");
    let pad = "a".repeat(INPUT_BYTES + 32);
    let batch_cmd = format!("# {pad} 🚀\nprintf 'BATCH_OK' > batch_ok.txt\n");
    assert!(batch_cmd.len() > INPUT_BYTES && batch_cmd.len() <= MAX_REMOTE_WRITE_BATCH_BYTES);
    port.write_input_batch(&auth_a, &scope_a, running.handle, batch_cmd.as_bytes())
        .await
        .unwrap();

    let deadline = Instant::now() + HANG_GUARD;
    while std::fs::read_to_string(&marker_file).ok().as_deref() != Some("BATCH_OK") {
        assert!(Instant::now() < deadline, "batched command did not run");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // Running shell is NOT released by `release_exited_session` or `reap_exited_sessions`.
    assert!(
        !port
            .release_exited_session(&scope_a, running.handle)
            .unwrap()
    );
    assert_eq!(port.reap_exited_sessions().unwrap(), 0);

    // Let `exiting` exit naturally, drain until `exited`, then verify selective reaping.
    port.write_input(&auth_a, &scope_a, exiting.handle, "echo BYE && exit\n")
        .await
        .unwrap();
    let mut cursor = 0;
    loop {
        assert!(Instant::now() < deadline, "exiting shell did not exit");
        let page = port
            .read_output(&auth_a, &scope_a, exiting.handle, cursor, true)
            .await
            .unwrap();
        cursor = page.next_cursor;
        if page.exited {
            break;
        }
    }
    assert!(
        port.release_exited_session(&scope_a, exiting.handle)
            .unwrap()
    );
    assert!(
        !port
            .release_exited_session(&scope_a, exiting.handle)
            .unwrap()
    );
    assert_eq!(port.session_count_for_project(&auth_a.project).unwrap(), 1);
    assert_eq!(port.active_session_count().unwrap(), 2);

    // `retain_projects` drops unowned project-b while preserving project-a.
    let live = HashSet::from([auth_a.project.clone()]);
    assert_eq!(port.retain_projects(&live).unwrap(), 1);
    assert_eq!(port.session_count_for_project(&auth_b.project).unwrap(), 0);
    assert_eq!(port.session_count_for_project(&auth_a.project).unwrap(), 1);

    // Closing last owner releases all sessions and buffered scrollback bytes.
    port.close_project(&auth_a.project).unwrap();
    assert_eq!(port.active_session_count().unwrap(), 0);
    assert_eq!(port.total_buffered_output_bytes().unwrap(), 0);
    assert_eq!(
        port.write_input(&auth_b, &scope_b, other_proj.handle, "x")
            .await,
        Err(TerminalError::UnknownSession)
    );
}
