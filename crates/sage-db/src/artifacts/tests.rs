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
            language: None,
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
            language: None,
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
            kind: ArtifactKind::Mermaid,
            language: None,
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
            language: None,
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
                language: None,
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
            language: None,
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
            language: None,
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
            .update_annotation_comment("p1", "c1", "plan", "ann-1", "Enforce STRICT + WAL")
            .unwrap()
    );
    assert!(
        !store
            .update_annotation_comment("p1", "c1", "plan", "missing", "No-op")
            .unwrap()
    );
    assert!(
        store
            .update_annotation_comment("p1", "c1", "plan", "ann-1", "   ")
            .is_err()
    );
    assert_eq!(
        store
            .read_artifact("p1", "c1", "plan", None)
            .unwrap()
            .annotations[0]
            .comment,
        "Enforce STRICT + WAL"
    );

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
    assert!(
        store
            .list_annotations("p1", "c1", "plan")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn supports_all_rich_kinds_and_migrates_legacy_three_kind_schema() {
    let root = temp_dir("legacy-migration");
    let db_path = root.join("artifacts.db");
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE chat_artifacts (
                id TEXT NOT NULL,
                project_id TEXT NOT NULL,
                chat_id TEXT NOT NULL,
                turn_id TEXT,
                title TEXT NOT NULL,
                kind TEXT NOT NULL CHECK(kind IN ('markdown', 'diagram', 'html')),
                summary TEXT NOT NULL,
                actionable INTEGER NOT NULL DEFAULT 0 CHECK(actionable IN (0, 1)),
                version INTEGER NOT NULL DEFAULT 1 CHECK(version >= 1 AND version <= 20),
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                PRIMARY KEY (project_id, chat_id, id)
            ) STRICT;
            CREATE TABLE artifact_versions (
                project_id TEXT NOT NULL,
                chat_id TEXT NOT NULL,
                artifact_id TEXT NOT NULL,
                version INTEGER NOT NULL CHECK(version >= 1 AND version <= 20),
                title TEXT NOT NULL,
                summary TEXT NOT NULL,
                content TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                PRIMARY KEY (project_id, chat_id, artifact_id, version),
                FOREIGN KEY (project_id, chat_id, artifact_id)
                    REFERENCES chat_artifacts (project_id, chat_id, id)
                    ON DELETE CASCADE
            ) STRICT;
            CREATE TABLE artifact_annotations (
                id TEXT NOT NULL,
                project_id TEXT NOT NULL,
                chat_id TEXT NOT NULL,
                artifact_id TEXT NOT NULL,
                version INTEGER NOT NULL CHECK(version >= 1 AND version <= 20),
                quote TEXT NOT NULL,
                anchor TEXT NOT NULL,
                comment TEXT NOT NULL,
                resolved INTEGER NOT NULL DEFAULT 0 CHECK(resolved IN (0, 1)),
                created_at INTEGER NOT NULL,
                resolved_at INTEGER,
                PRIMARY KEY (project_id, chat_id, artifact_id, id),
                FOREIGN KEY (project_id, chat_id, artifact_id)
                    REFERENCES chat_artifacts (project_id, chat_id, id)
                    ON DELETE CASCADE
            ) STRICT;
            INSERT INTO chat_artifacts
                (id, project_id, chat_id, turn_id, title, kind, summary, actionable, version, created_at, updated_at)
                VALUES ('legacy-diag', 'p1', 'c1', NULL, 'Old Diagram', 'diagram', 'Legacy', 0, 1, 10, 10);
            INSERT INTO artifact_versions
                (project_id, chat_id, artifact_id, version, title, summary, content, created_at)
                VALUES ('p1', 'c1', 'legacy-diag', 1, 'Old Diagram', 'Legacy', 'graph TD; A-->B;', 10);",
        )
        .unwrap();
    }

    let store = ArtifactStore::open_in_directory(&root).unwrap();
    let migrated = store
        .read_artifact("p1", "c1", "legacy-diag", None)
        .unwrap();
    assert_eq!(migrated.summary.kind, ArtifactKind::Mermaid);
    assert_eq!(migrated.summary.language, None);

    let all_kinds = [
        ("k-md", ArtifactKind::Markdown, None),
        ("k-mmd", ArtifactKind::Mermaid, None),
        ("k-svg", ArtifactKind::Svg, None),
        ("k-html", ArtifactKind::Html, None),
        ("k-csv", ArtifactKind::Csv, None),
        ("k-code", ArtifactKind::Code, Some("rust")),
        ("k-img", ArtifactKind::Image, None),
        ("k-aud", ArtifactKind::Audio, None),
        ("k-vid", ArtifactKind::Video, None),
        ("k-wid", ArtifactKind::Widget, None),
    ];
    for (idx, (id, kind, lang)) in all_kinds.into_iter().enumerate() {
        let rec = store
            .create_artifact(&CreateArtifactInput {
                project_id: "p1".into(),
                chat_id: "c1".into(),
                turn_id: None,
                id: id.into(),
                title: format!("Title {id}"),
                kind,
                language: lang.map(str::to_owned),
                content: format!("payload-{id}"),
                summary: format!("summary-{id}"),
                actionable: false,
                now_ms: 100 + idx as i64,
            })
            .unwrap();
        assert_eq!(rec.summary.kind, kind);
        assert_eq!(rec.summary.language.as_deref(), lang);
    }
    assert_eq!(store.list_artifacts("p1", "c1").unwrap().len(), 11);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn migrates_ten_kind_pre_widget_schema_losslessly_and_is_idempotent() {
    let root = temp_dir("ten-kind-pre-widget");
    fs::create_dir_all(&root).unwrap();
    let db_path = root.join("artifacts.db");
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE chat_artifacts (
                id TEXT NOT NULL, project_id TEXT NOT NULL, chat_id TEXT NOT NULL, turn_id TEXT,
                title TEXT NOT NULL,
                kind TEXT NOT NULL CHECK(kind IN ('markdown', 'mermaid', 'svg', 'html', 'csv', 'code', 'image', 'audio', 'video', 'diagram')),
                language TEXT, summary TEXT NOT NULL,
                actionable INTEGER NOT NULL DEFAULT 0 CHECK(actionable IN (0, 1)),
                version INTEGER NOT NULL DEFAULT 1 CHECK(version >= 1 AND version <= 200),
                created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
                PRIMARY KEY (project_id, chat_id, id)
            ) STRICT;
            CREATE TABLE artifact_versions (
                project_id TEXT NOT NULL, chat_id TEXT NOT NULL, artifact_id TEXT NOT NULL,
                version INTEGER NOT NULL CHECK(version >= 1 AND version <= 200),
                title TEXT NOT NULL, summary TEXT NOT NULL, content TEXT NOT NULL, created_at INTEGER NOT NULL,
                PRIMARY KEY (project_id, chat_id, artifact_id, version),
                FOREIGN KEY (project_id, chat_id, artifact_id) REFERENCES chat_artifacts (project_id, chat_id, id) ON DELETE CASCADE
            ) STRICT;
            CREATE TABLE artifact_annotations (
                id TEXT NOT NULL, project_id TEXT NOT NULL, chat_id TEXT NOT NULL, artifact_id TEXT NOT NULL,
                version INTEGER NOT NULL CHECK(version >= 1 AND version <= 200),
                quote TEXT NOT NULL, anchor TEXT NOT NULL, comment TEXT NOT NULL,
                resolved INTEGER NOT NULL DEFAULT 0 CHECK(resolved IN (0, 1)),
                created_at INTEGER NOT NULL, resolved_at INTEGER,
                PRIMARY KEY (project_id, chat_id, artifact_id, id),
                FOREIGN KEY (project_id, chat_id, artifact_id) REFERENCES chat_artifacts (project_id, chat_id, id) ON DELETE CASCADE
            ) STRICT;
            INSERT INTO chat_artifacts VALUES ('doc-1','p1','c1',NULL,'Spec','markdown',NULL,'S',0,2,10,20);
            INSERT INTO artifact_versions VALUES ('p1','c1','doc-1',1,'Spec','S','v1 body',10),('p1','c1','doc-1',2,'Spec','S','v2 body',20);
            INSERT INTO artifact_annotations VALUES ('ann-1','p1','c1','doc-1',2,'v2 body','a1','keep me',0,25,NULL);",
        )
        .unwrap();
    }

    let store = ArtifactStore::open_in_directory(&root).unwrap();
    let v1 = store.read_artifact("p1", "c1", "doc-1", Some(1)).unwrap();
    let v2 = store.read_artifact("p1", "c1", "doc-1", None).unwrap();
    assert_eq!(v1.content, "v1 body");
    assert_eq!(v2.content, "v2 body");
    assert_eq!(v2.unresolved_annotations.len(), 1);
    assert_eq!(v2.unresolved_annotations[0].comment, "keep me");

    let widget = store
        .create_artifact(&CreateArtifactInput {
            project_id: "p1".into(),
            chat_id: "c1".into(),
            turn_id: None,
            id: "w-1".into(),
            title: "KPI".into(),
            kind: ArtifactKind::Widget,
            language: None,
            content: r#"{"root":{"type":"divider"}}"#.into(),
            summary: "w".into(),
            actionable: false,
            now_ms: 30,
        })
        .unwrap();
    assert_eq!(widget.summary.kind, ArtifactKind::Widget);
    drop(store);

    let schema_ver_before: i64 = rusqlite::Connection::open(&db_path)
        .unwrap()
        .query_row("PRAGMA schema_version", [], |r| r.get(0))
        .unwrap();
    let _reopened = ArtifactStore::open_in_directory(&root).unwrap();
    let schema_ver_after: i64 = rusqlite::Connection::open(&db_path)
        .unwrap()
        .query_row("PRAGMA schema_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        schema_ver_before, schema_ver_after,
        "second open must not rebuild schema again"
    );
    let _ = fs::remove_dir_all(root);
}
