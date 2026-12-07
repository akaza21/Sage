use std::path::PathBuf;

use sage_acp_core::adapter::ResourceMapper;
use sage_acp_protocol::{
    contract::SageRootId,
    intent::{FileChangeOperation, SafeResourceRef, UnavailableResourceReason},
};

use super::*;

struct CreatedFileMapper(PathBuf);

impl ResourceMapper for CreatedFileMapper {
    fn map_existing(&self, path: &str) -> Result<SafeResourceRef, UnavailableResourceReason> {
        if path != self.0.to_str().expect("target path") || !self.0.is_file() {
            return Err(UnavailableResourceReason::Unsupported);
        }
        SafeResourceRef::new(
            SageRootId::parse("root-created-file").expect("root id"),
            "captured.txt",
        )
        .map_err(|_| UnavailableResourceReason::Unsupported)
    }
}

fn captured_turn(
    label: &str,
    epoch: u64,
) -> (TestTempDir, NativeRuntime, CreatedFileMapper, Value) {
    let (root, mut runtime) = ready_opencode(label, epoch);
    let target = root.join("captured.txt");
    let fixture = captured_fixture(&target);
    send(
        &mut runtime,
        prompt_command("create captured file", label, Ask),
    );
    (root, runtime, CreatedFileMapper(target), fixture)
}

fn feed(
    runtime: &mut NativeRuntime,
    mapper: &CreatedFileMapper,
    fixture: &Value,
    name: &str,
) -> AdapterBatch {
    runtime
        .ingest(&frame(fixture[name].clone()), mapper)
        .expect(name)
}

fn has_file_change(events: &[AdapterEvent]) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            AdapterEvent::Item {
                payload: NormalizedPayload::FileChangeDiff { .. },
                ..
            } | AdapterEvent::FilePair { .. }
        )
    })
}

#[test]
fn captured_created_file_is_published_only_after_approved_write_and_completion() {
    let (_root, mut runtime, mapper, fixture) = captured_turn("created-file", 61);
    for name in ["toolStart", "toolProgress"] {
        let batch = feed(&mut runtime, &mapper, &fixture, name);
        assert!(!has_file_change(batch.events()));
    }
    let permission = feed(&mut runtime, &mapper, &fixture, "permission");
    assert!(has_card(&permission));
    assert!(!has_file_change(permission.events()));
    approve(&mut runtime, "created-file", 61);
    let write = feed(&mut runtime, &mapper, &fixture, "clientWrite");
    assert_eq!(first_egress(&write)["result"], json!({}));
    assert!(!has_file_change(write.events()));
    assert_eq!(
        std::fs::read_to_string(&mapper.0).expect("file"),
        "RAW APPROVED PROBE"
    );
    let completed = feed(&mut runtime, &mapper, &fixture, "toolComplete");
    assert!(completed.events().iter().any(|event| matches!(
        event,
        AdapterEvent::Item {
            payload: NormalizedPayload::FileChangeDiff {
                operation: FileChangeOperation::Created,
                additions: Some(1),
                deletions: Some(0),
                ..
            },
            ..
        }
    )));
    assert!(completed.events().iter().any(|event| matches!(
        event,
        AdapterEvent::FilePair { old_text, new_text, .. }
            if old_text.is_empty() && new_text == "RAW APPROVED PROBE"
    )));
    let duplicate = feed(&mut runtime, &mapper, &fixture, "toolComplete");
    assert!(!has_file_change(duplicate.events()));
}

#[test]
fn differing_or_refused_client_write_never_projects_the_proposed_created_diff() {
    for (label, differing) in [("different-write", true), ("refused-write", false)] {
        let (root, mut runtime, mapper, mut fixture) = captured_turn(label, 62);
        for name in ["toolStart", "toolProgress", "permission"] {
            feed(&mut runtime, &mapper, &fixture, name);
        }
        approve(&mut runtime, label, 62);
        if differing {
            fixture["clientWrite"]["params"]["content"] = json!("DIFFERENT");
        } else {
            fixture["clientWrite"]["params"]["path"] =
                json!(root.join("wrong.txt").to_str().expect("wrong path"));
        }
        let write = feed(&mut runtime, &mapper, &fixture, "clientWrite");
        if differing {
            assert_eq!(write.egress().len(), 1);
            assert_eq!(
                std::fs::read_to_string(&mapper.0).expect("file"),
                "DIFFERENT"
            );
        } else {
            assert!(first_egress(&write).get("error").is_some());
            assert!(!mapper.0.exists());
        }
        let completed = feed(&mut runtime, &mapper, &fixture, "toolComplete");
        assert!(!has_file_change(completed.events()), "{label}");
    }
}
