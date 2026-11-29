use serde_json::json;

use super::*;
use crate::acp::background_output::{OutputReadError, OutputSource, read_file, source};

#[test]
fn a_background_tasks_last_report_names_the_only_file_read_for_its_output() {
    let directory = std::env::temp_dir().join(format!("sage-claude-task-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    let output = directory.join("b1.output");
    std::fs::write(&output, "running tests\nall passed\n").unwrap();
    let session = format!("claude-{}", uuid::Uuid::new_v4());
    let mut bridge = SdkBridge::new(session.clone(), None);
    bridge
        .inbound(
            &json!({"type":"system","subtype":"task_started","task_id":"b1",
            "description":"Run the test suite","task_type":"local_bash"}),
        )
        .unwrap();
    assert_eq!(
        source(&session, "task:b1"),
        None,
        "no file is known while it runs"
    );
    bridge
        .inbound(&json!({"type":"system","subtype":"task_notification","task_id":"b1",
            "status":"completed","output_file":output.to_str().unwrap(),"summary":"All tests passed"}))
        .unwrap();
    let Some(OutputSource::File { path, identity }) = source(&session, "task:b1") else {
        panic!("the reported file is remembered");
    };
    assert_eq!(path, output);
    let read = read_file(&path, identity, 0).unwrap();
    assert_eq!(read.text, "running tests\nall passed\n");

    // A report naming no readable file leaves nothing to read.
    bridge
        .inbound(
            &json!({"type":"system","subtype":"task_started","task_id":"b2","description":"Watch"}),
        )
        .unwrap();
    bridge
        .inbound(
            &json!({"type":"system","subtype":"task_notification","task_id":"b2",
            "status":"completed","output_file":"","summary":"Done"}),
        )
        .unwrap();
    assert_eq!(source(&session, "task:b2"), None);

    // The file replaced after the report is refused, and an ended runtime
    // forgets its tasks.
    std::fs::remove_file(&output).unwrap();
    std::fs::write(&output, "other").unwrap();
    assert_eq!(read_file(&path, identity, 0), Err(OutputReadError::Changed));
    drop(bridge);
    assert_eq!(source(&session, "task:b1"), None);
    std::fs::remove_dir_all(directory).unwrap();
}
