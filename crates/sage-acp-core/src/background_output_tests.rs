use std::io::Write;

use super::*;

fn temp_file(contents: &[u8]) -> (PathBuf, PathBuf) {
    let directory = std::env::temp_dir().join(format!("sage-task-output-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("task.output");
    std::fs::write(&path, contents).unwrap();
    (directory, path)
}

#[test]
fn a_cursor_streams_increments_and_a_window_drops_the_oldest_bytes() {
    let first = read_text("hello", 0);
    assert_eq!(
        (first.text.as_str(), first.start, first.next),
        ("hello", 0, 5)
    );
    let more = read_text("hello world", first.next);
    assert_eq!(
        (more.text.as_str(), more.next, more.dropped),
        (" world", 11, 0)
    );
    let idle = read_text("hello world", more.next);
    assert_eq!((idle.text.as_str(), idle.next), ("", 11));

    // Past the window only its latest bytes are served, and the gap is counted.
    let big = "x".repeat(TASK_WINDOW_BYTES as usize + 10);
    let late = read_text(&big, 0);
    assert_eq!(late.start, 10);
    assert_eq!(late.dropped, 10);
    assert_eq!(late.text.len(), READ_BYTES);
    assert_eq!(late.size, big.len() as u64);
}

#[test]
fn a_character_cut_by_the_read_limit_waits_for_the_next_read() {
    let mut text = "a".repeat(READ_BYTES - 1);
    text.push('é');
    text.push('z');
    let first = read_text(&text, 0);
    assert_eq!(first.next, (READ_BYTES - 1) as u64);
    let second = read_text(&text, first.next);
    assert_eq!(second.text, "éz");
}

#[test]
fn a_named_file_is_read_in_increments_and_refused_once_replaced() {
    let (directory, path) = temp_file(b"line one\n");
    let named = file_identity(&path).unwrap();
    let first = read_file(&path, named, 0).unwrap();
    assert_eq!(first.text, "line one\n");
    std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"line two\n")
        .unwrap();
    let second = read_file(&path, named, first.next).unwrap();
    assert_eq!((second.text.as_str(), second.dropped), ("line two\n", 0));

    assert_eq!(
        read_file(&directory, named, 0),
        Err(OutputReadError::Changed),
        "a directory is not an output file"
    );
    assert_eq!(
        read_file(Path::new("task.output"), named, 0),
        Err(OutputReadError::Changed),
        "a relative path is refused"
    );
    std::fs::remove_file(&path).unwrap();
    assert_eq!(read_file(&path, named, 0), Err(OutputReadError::Changed));
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn the_registry_keeps_bounded_tasks_per_session_and_forgets_an_ended_runtime() {
    let session = format!("session-{}", uuid::Uuid::new_v4());
    for index in 0..=MAX_TASKS_PER_SESSION {
        remember(
            &session,
            &format!("task-{index}"),
            OutputSource::CommandItem {
                external_item_id: format!("call-{index}"),
            },
        );
    }
    assert_eq!(
        source(&session, "task-0"),
        None,
        "the oldest task is dropped"
    );
    assert_eq!(
        source(&session, &format!("task-{MAX_TASKS_PER_SESSION}")),
        Some(OutputSource::CommandItem {
            external_item_id: format!("call-{MAX_TASKS_PER_SESSION}")
        })
    );
    forget_session(&session);
    assert_eq!(source(&session, "task-1"), None);
}
