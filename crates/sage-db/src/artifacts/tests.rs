use std::fs;

use sage_core::error::AppError;

use super::*;
use sage_core::artifacts::{
    MAX_ARTIFACTS_PER_CHAT, MAX_CONTENT_BYTES, MAX_SUMMARY_BYTES, MAX_TITLE_BYTES,
    MAX_VERSIONS_PER_ARTIFACT,
};

fn temp_dir(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "sage-artifacts-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn creates_updates_lists_and_mirrors_files_under_profile_dir() {
    let root = temp_dir("mirror");
    let store = ArtifactStore::open_in_directory(&root).unwrap();

    let created = store
        .create_artifact(&CreateArtifactInput {
            project_id: "proj-1".into(),
            chat_id: "chat-1".into(),
            turn_id: Some("turn-1".into()),
            id: "arch-plan".into(),
            title: "Architecture Plan".into(),
            kind: ArtifactKind::Markdown,
            content: "# Plan\n\nStep 1".into(),
            summary: "High-level rollout plan".into(),
            actionable: true,
            now_ms: 100,
        })
        .unwrap();

    assert_eq!(created.summary.version, 1);
    assert!(created.summary.actionable);
    let expected_file = root
        .join("artifacts")
        .join("proj-1")
        .join("chat-1")
        .join("arch-plan.md");
    assert_eq!(
        created.summary.file_path.as_deref(),
        Some(expected_file.to_string_lossy().as_ref())
    );
    assert_eq!(
        fs::read_to_string(&expected_file).unwrap(),
        "# Plan\n\nStep 1"
    );

    let updated = store
        .update_artifact(&UpdateArtifactInput {
            project_id: "proj-1".into(),
            chat_id: "chat-1".into(),
            turn_id: Some("turn-2".into()),
            id: "arch-plan".into(),
            content: "# Plan\n\nStep 1\nStep 2".into(),
            summary: Some("Updated rollout plan".into()),
            title: None,
            now_ms: 200,
        })
        .unwrap();

    assert_eq!(updated.summary.version, 2);
    assert_eq!(updated.summary.summary, "Updated rollout plan");
    assert_eq!(updated.versions.len(), 2);
    assert_eq!(
        fs::read_to_string(&expected_file).unwrap(),
        "# Plan\n\nStep 1\nStep 2"
    );

    let v1 = store
        .read_artifact("proj-1", "chat-1", "arch-plan", Some(1))
        .unwrap();
    assert_eq!(v1.requested_version, 1);
    assert_eq!(v1.summary.version, 2);
    assert_eq!(v1.content, "# Plan\n\nStep 1");

    let listed = store.list_artifacts("proj-1", "chat-1").unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].version, 2);

    store.purge_chat("proj-1", "chat-1").unwrap();
    assert!(store.list_artifacts("proj-1", "chat-1").unwrap().is_empty());
    assert!(!expected_file.exists());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn enforces_bounds_and_caps_fail_closed() {
    let store = ArtifactStore::open_in_memory().unwrap();

    let too_long_title = "a".repeat(MAX_TITLE_BYTES + 1);
    assert!(matches!(
        store.create_artifact(&CreateArtifactInput {
            project_id: "p1".into(),
            chat_id: "c1".into(),
            turn_id: None,
            id: "a1".into(),
            title: too_long_title,
            kind: ArtifactKind::Markdown,
            content: "hi".into(),
            summary: "ok".into(),
            actionable: false,
            now_ms: 1,
        }),
        Err(AppError::InvalidRequest(_))
    ));

    let too_long_summary = "b".repeat(MAX_SUMMARY_BYTES + 1);
    assert!(matches!(
        store.create_artifact(&CreateArtifactInput {
            project_id: "p1".into(),
            chat_id: "c1".into(),
            turn_id: None,
            id: "a1".into(),
            title: "ok".into(),
            kind: ArtifactKind::Diagram,
            content: "flowchart LR\nA-->B".into(),
            summary: too_long_summary,
            actionable: false,
            now_ms: 1,
        }),
        Err(AppError::InvalidRequest(_))
    ));

    let too_big_content = "x".repeat(MAX_CONTENT_BYTES + 1);
    assert!(matches!(
        store.create_artifact(&CreateArtifactInput {
            project_id: "p1".into(),
            chat_id: "c1".into(),
            turn_id: None,
            id: "a1".into(),
            title: "ok".into(),
            kind: ArtifactKind::Html,
            content: too_big_content,
            summary: "ok".into(),
            actionable: false,
            now_ms: 1,
        }),
        Err(AppError::ResourceLimit(_))
    ));

    for i in 0..MAX_ARTIFACTS_PER_CHAT {
        store
            .create_artifact(&CreateArtifactInput {
                project_id: "p1".into(),
                chat_id: "c1".into(),
                turn_id: None,
                id: format!("art-{i}"),
                title: format!("Artifact {i}"),
                kind: ArtifactKind::Markdown,
                content: "body".into(),
                summary: "sum".into(),
                actionable: false,
                now_ms: i as i64 + 1,
            })
            .unwrap();
    }

    assert!(matches!(
        store.create_artifact(&CreateArtifactInput {
            project_id: "p1".into(),
            chat_id: "c1".into(),
            turn_id: None,
            id: "art-overflow".into(),
            title: "Overflow".into(),
            kind: ArtifactKind::Markdown,
            content: "body".into(),
            summary: "sum".into(),
            actionable: false,
            now_ms: 99,
        }),
        Err(AppError::ResourceLimit(_))
    ));

    for v in 2..=MAX_VERSIONS_PER_ARTIFACT {
        store
            .update_artifact(&UpdateArtifactInput {
                project_id: "p1".into(),
                chat_id: "c1".into(),
                turn_id: None,
                id: "art-0".into(),
                content: format!("v{v}"),
                summary: None,
                title: None,
                now_ms: v + 100,
            })
            .unwrap();
    }

    assert!(matches!(
        store.update_artifact(&UpdateArtifactInput {
            project_id: "p1".into(),
            chat_id: "c1".into(),
            turn_id: None,
            id: "art-0".into(),
            content: "v21".into(),
            summary: None,
            title: None,
            now_ms: 200,
        }),
        Err(AppError::ResourceLimit(_))
    ));
}

#[test]
fn annotation_lifecycle_filters_unresolved_and_tracks_resolved() {
    let store = ArtifactStore::open_in_memory().unwrap();
    store
        .create_artifact(&CreateArtifactInput {
            project_id: "p1".into(),
            chat_id: "c1".into(),
            turn_id: None,
            id: "plan".into(),
            title: "Plan".into(),
            kind: ArtifactKind::Markdown,
            content: "## Phase 1\nUse SQLite.".into(),
            summary: "DB plan".into(),
            actionable: true,
            now_ms: 10,
        })
        .unwrap();

    let note = store
        .create_annotation(&CreateAnnotationInput {
            id: "ann-1".into(),
            project_id: "p1".into(),
            chat_id: "c1".into(),
            artifact_id: "plan".into(),
            version: None,
            quote: "Use SQLite.".into(),
            anchor: "section:phase-1".into(),
            comment: "Also enforce STRICT tables".into(),
            now_ms: 20,
        })
        .unwrap();
    assert!(!note.resolved);

    let read = store.read_artifact("p1", "c1", "plan", None).unwrap();
    assert_eq!(read.unresolved_annotations.len(), 1);
    assert_eq!(read.summary.unresolved_annotation_count, 1);
    assert_eq!(read.summary.resolved_annotation_count, 0);

    assert!(
        store
            .set_annotation_resolved("p1", "c1", "plan", "ann-1", true, 30)
            .unwrap()
    );

    let after = store.read_artifact("p1", "c1", "plan", None).unwrap();
    assert!(after.unresolved_annotations.is_empty());
    assert_eq!(after.summary.unresolved_annotation_count, 0);
    assert_eq!(after.summary.resolved_annotation_count, 1);
    assert!(
        store
            .delete_annotation("p1", "c1", "plan", "ann-1")
            .unwrap()
    );
    assert!(
        store
            .read_artifact("p1", "c1", "plan", None)
            .unwrap()
            .annotations
            .is_empty()
    );
}
