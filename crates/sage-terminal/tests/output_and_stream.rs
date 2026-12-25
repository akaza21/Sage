use sage_terminal::{
    OUTPUT_BYTES, OUTPUT_CHUNK_BYTES, OUTPUT_LINES, OUTPUT_PAGE_BYTES, TerminalError,
    TerminalOutputBuffer,
};

#[test]
fn bounded_output_ring_enforces_byte_line_chunk_caps_and_paged_cursors() {
    let buffer = TerminalOutputBuffer::new();
    assert_eq!(
        buffer.append(&vec![b'x'; OUTPUT_CHUNK_BYTES + 1]),
        Err(TerminalError::Backend)
    );
    assert_eq!(buffer.page(1), Err(TerminalError::InvalidInput));

    for _ in 0..(OUTPUT_BYTES / OUTPUT_CHUNK_BYTES) {
        buffer.append(&vec![b'x'; OUTPUT_CHUNK_BYTES]).unwrap();
    }
    let page0 = buffer.page(0).unwrap();
    assert!(!page0.truncated);
    assert_eq!(page0.truncations, 0);
    assert_eq!(page0.bytes.len(), OUTPUT_PAGE_BYTES);
    assert_eq!(page0.next_cursor, OUTPUT_PAGE_BYTES as u64);

    buffer.append(b"y").unwrap();
    let overflow = buffer.page(0).unwrap();
    assert!(overflow.truncated);
    assert_eq!(overflow.truncations, 1);
    assert_eq!(overflow.next_cursor, 1 + OUTPUT_PAGE_BYTES as u64);

    for _ in 0..OUTPUT_LINES {
        buffer.append(b"z\n").unwrap();
    }
    let after_lines = buffer.page(0).unwrap();
    assert!(after_lines.truncations > overflow.truncations);
    let mut cursor = after_lines.truncations;
    let mut newline_count = 0usize;
    loop {
        let page = buffer.page(cursor).unwrap();
        newline_count += page.bytes.iter().filter(|&&b| b == b'\n').count();
        if page.next_cursor == cursor {
            break;
        }
        cursor = page.next_cursor;
    }
    assert_eq!(newline_count, OUTPUT_LINES - 1);
}
