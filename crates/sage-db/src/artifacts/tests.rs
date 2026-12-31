use std::fs;

use sage_core::{
    artifacts::{
        MAX_ARTIFACTS_PER_CHAT, MAX_CONTENT_BYTES, MAX_SUMMARY_BYTES, MAX_TITLE_BYTES,
        MAX_VERSIONS_PER_ARTIFACT,
    },
    error::AppError,
};
use sage_test_support::temp_dir::TestTempDir;

use super::*;

fn plan() -> CreateArtifactInput {
    CreateArtifactInput {
        project_id: "p1".into(),
        chat_id: "c1".into(),
        turn_id: None,
        id: "plan".into(),
        title: "Plan".into(),
        kind: ArtifactKind::Markdown,
        language: None,
        content: "Step 1".into(),
        summary: "Rollout".into(),
        actionable: true,
        now_ms: 100,
    }
}

fn update(content: &str) -> UpdateArtifactInput {
    UpdateArtifactInput {
        project_id: "p1".into(),
        chat_id: "c1".into(),
        turn_id: None,
        id: "plan".into(),
        content: content.into(),
        summary: None,
        title: None,
        now_ms: 200,
    }
}

#[test]
fn an_artifact_keeps_every_version_and_mirrors_the_latest_to_a_file() {
    let root = TestTempDir::new("sage-artifacts-mirror");
    let store = ArtifactStore::open_in_directory(&root).unwrap();
    let created = store.create_artifact(&plan()).unwrap();
    let file = root.join("artifacts").join("p1").join("c1").join("plan.md");
    assert_eq!(
        created.summary.file_path.as_deref(),
        Some(file.to_string_lossy().as_ref())
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "Step 1");

    let updated = store.update_artifact(&update("Step 2")).unwrap();
    assert_eq!((updated.summary.version, updated.versions.len()), (2, 2));
    assert_eq!(fs::read_to_string(&file).unwrap(), "Step 2");
    let first = store.read_artifact("p1", "c1", "plan", Some(1)).unwrap();
    assert_eq!(
        (first.content.as_str(), first.summary.version),
        ("Step 1", 2)
    );
    assert_eq!(store.list_artifacts("p1", "c1").unwrap().len(), 1);

    store.purge_chat("p1", "c1").unwrap();
    assert!(store.list_artifacts("p1", "c1").unwrap().is_empty());
    assert!(!file.exists());
}

#[test]
fn oversized_and_surplus_artifacts_are_refused() {
    let store = ArtifactStore::open_in_memory().unwrap();
    let long_title = CreateArtifactInput {
        title: "a".repeat(MAX_TITLE_BYTES + 1),
        ..plan()
    };
    let long_summary = CreateArtifactInput {
        summary: "b".repeat(MAX_SUMMARY_BYTES + 1),
        ..plan()
    };
    for input in [long_title, long_summary] {
        assert!(matches!(
            store.create_artifact(&input),
            Err(AppError::InvalidRequest(_))
        ));
    }
    let long_content = CreateArtifactInput {
        content: "x".repeat(MAX_CONTENT_BYTES + 1),
        ..plan()
    };
    assert!(matches!(
        store.create_artifact(&long_content),
        Err(AppError::ResourceLimit(_))
    ));

    store.create_artifact(&plan()).unwrap();
    for version in 2..=MAX_VERSIONS_PER_ARTIFACT {
        store
            .update_artifact(&update(&format!("v{version}")))
            .unwrap();
    }
    assert!(matches!(
        store.update_artifact(&update("one too many")),
        Err(AppError::ResourceLimit(_))
    ));
    for index in 1..=MAX_ARTIFACTS_PER_CHAT {
        let another = CreateArtifactInput {
            id: format!("plan-{index}"),
            ..plan()
        };
        let result = store.create_artifact(&another);
        if index < MAX_ARTIFACTS_PER_CHAT {
            result.unwrap();
        } else {
            assert!(matches!(result, Err(AppError::ResourceLimit(_))));
        }
    }
}

#[test]
fn an_annotation_can_be_edited_resolved_and_deleted() {
    let store = ArtifactStore::open_in_memory().unwrap();
    store.create_artifact(&plan()).unwrap();
    let note = CreateAnnotationInput {
        id: "note".into(),
        project_id: "p1".into(),
        chat_id: "c1".into(),
        artifact_id: "plan".into(),
        version: None,
        quote: "Step 1".into(),
        anchor: "section:step-1".into(),
        anchor_kind: None,
        anchor_json: None,
        comment: "Why?".into(),
        now_ms: 20,
    };
    store.create_annotation(&note).unwrap();
    let edit = |id, comment| store.update_annotation_comment("p1", "c1", "plan", id, comment);
    assert!(edit("note", "How?").unwrap());
    assert!(!edit("missing", "How?").unwrap());
    assert!(edit("note", "   ").is_err());
    let read = || store.read_artifact("p1", "c1", "plan", None).unwrap();
    let open = read();
    assert_eq!(open.unresolved_annotations[0].comment, "How?");
    assert_eq!(open.summary.unresolved_annotation_count, 1);

    assert!(
        store
            .set_annotation_resolved("p1", "c1", "plan", "note", true, 30)
            .unwrap()
    );
    let resolved = read();
    assert!(resolved.unresolved_annotations.is_empty());
    assert_eq!(resolved.summary.unresolved_annotation_count, 0);
    assert_eq!(resolved.summary.resolved_annotation_count, 1);
    assert!(store.delete_annotation("p1", "c1", "plan", "note").unwrap());
    assert!(read().annotations.is_empty());
}

fn old_database(root: &TestTempDir, kinds: &str, max_version: u32, language: &str) {
    let connection = Connection::open(root.join("artifacts.db")).unwrap();
    connection
        .execute_batch(&format!(
            "CREATE TABLE chat_artifacts (
                id TEXT NOT NULL,
                project_id TEXT NOT NULL,
                chat_id TEXT NOT NULL,
                turn_id TEXT,
                title TEXT NOT NULL,
                kind TEXT NOT NULL CHECK(kind IN ({kinds})),
                {language}
                summary TEXT NOT NULL,
                actionable INTEGER NOT NULL DEFAULT 0 CHECK(actionable IN (0, 1)),
                version INTEGER NOT NULL DEFAULT 1 CHECK(version >= 1 AND version <= {max_version}),
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                PRIMARY KEY (project_id, chat_id, id)
            ) STRICT;
            CREATE TABLE artifact_versions (
                project_id TEXT NOT NULL,
                chat_id TEXT NOT NULL,
                artifact_id TEXT NOT NULL,
                version INTEGER NOT NULL CHECK(version >= 1 AND version <= {max_version}),
                title TEXT NOT NULL,
                summary TEXT NOT NULL,
                content TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                PRIMARY KEY (project_id, chat_id, artifact_id, version),
                FOREIGN KEY (project_id, chat_id, artifact_id)
                    REFERENCES chat_artifacts (project_id, chat_id, id) ON DELETE CASCADE
            ) STRICT;
            CREATE TABLE artifact_annotations (
                id TEXT NOT NULL,
                project_id TEXT NOT NULL,
                chat_id TEXT NOT NULL,
                artifact_id TEXT NOT NULL,
                version INTEGER NOT NULL CHECK(version >= 1 AND version <= {max_version}),
                quote TEXT NOT NULL,
                anchor TEXT NOT NULL,
                comment TEXT NOT NULL,
                resolved INTEGER NOT NULL DEFAULT 0 CHECK(resolved IN (0, 1)),
                created_at INTEGER NOT NULL,
                resolved_at INTEGER,
                PRIMARY KEY (project_id, chat_id, artifact_id, id),
                FOREIGN KEY (project_id, chat_id, artifact_id)
                    REFERENCES chat_artifacts (project_id, chat_id, id) ON DELETE CASCADE
            ) STRICT;
            INSERT INTO chat_artifacts(id,project_id,chat_id,title,kind,summary,version,created_at,updated_at)
                VALUES ('old','p1','c1','Old','diagram','Legacy',2,10,20);
            INSERT INTO artifact_versions
                VALUES ('p1','c1','old',1,'Old','Legacy','v1 body',10),('p1','c1','old',2,'Old','Legacy','v2 body',20);
            INSERT INTO artifact_annotations
                VALUES ('note','p1','c1','old',2,'v2 body','a1','keep me',0,25,NULL);"
        ))
        .unwrap();
}

#[test]
fn every_old_schema_upgrades_once_with_its_rows_and_takes_every_kind() {
    let before_widgets =
        "'markdown', 'mermaid', 'svg', 'html', 'csv', 'code', 'image', 'audio', 'video', 'diagram'";
    for (kinds, max_version, language) in [
        ("'markdown', 'diagram', 'html'", 20, ""),
        (before_widgets, 200, "language TEXT,"),
    ] {
        let root = TestTempDir::new("sage-artifacts-upgrade");
        old_database(&root, kinds, max_version, language);
        let store = ArtifactStore::open_in_directory(&root).unwrap();
        let latest = store.read_artifact("p1", "c1", "old", None).unwrap();
        assert_eq!(latest.summary.kind, ArtifactKind::Mermaid, "{kinds}");
        assert_eq!(latest.content, "v2 body", "{kinds}");
        assert_eq!(latest.unresolved_annotations[0].comment, "keep me");
        let first = store.read_artifact("p1", "c1", "old", Some(1)).unwrap();
        assert_eq!(first.content, "v1 body", "{kinds}");

        for (kind, language) in [
            (ArtifactKind::Markdown, None),
            (ArtifactKind::Mermaid, None),
            (ArtifactKind::Svg, None),
            (ArtifactKind::Html, None),
            (ArtifactKind::Csv, None),
            (ArtifactKind::Code, Some("rust")),
            (ArtifactKind::Image, None),
            (ArtifactKind::Audio, None),
            (ArtifactKind::Video, None),
            (ArtifactKind::Widget, None),
        ] {
            let input = CreateArtifactInput {
                id: format!("{kind:?}"),
                kind,
                language: language.map(str::to_owned),
                ..plan()
            };
            let created = store.create_artifact(&input).unwrap().summary;
            assert_eq!(
                (created.kind, created.language.as_deref()),
                (kind, language)
            );
        }
        drop(store);

        let schema_version = || -> i64 {
            Connection::open(root.join("artifacts.db"))
                .unwrap()
                .query_row("PRAGMA schema_version", [], |row| row.get(0))
                .unwrap()
        };
        let upgraded = schema_version();
        ArtifactStore::open_in_directory(&root).unwrap();
        assert_eq!(schema_version(), upgraded, "a second open rebuilt {kinds}");
    }
}

#[test]
fn search_artifacts_matches_fields_unicode_and_follows_chat_move() {
    let root = TestTempDir::new("sage-artifacts-search-move");
    let store = ArtifactStore::open_in_directory(&root).unwrap();
    for (id, title, kind, language, summary, now_ms) in [
        (
            "auth-flow",
            "Auth flow",
            ArtifactKind::Mermaid,
            None,
            "Login steps",
            100,
        ),
        (
            "q4-kpi",
            "École metrics",
            ArtifactKind::Widget,
            None,
            "Revenue 100% view",
            200,
        ),
        (
            "api-rs",
            "Client code",
            ArtifactKind::Code,
            Some("rust"),
            "HTTP client",
            300,
        ),
    ] {
        store
            .create_artifact(&CreateArtifactInput {
                id: id.into(),
                title: title.into(),
                kind,
                language: language.map(str::to_owned),
                summary: summary.into(),
                now_ms,
                ..plan()
            })
            .unwrap();
    }
    let recent: Vec<_> = store
        .search_artifacts("", 2)
        .unwrap()
        .into_iter()
        .map(|a| a.id)
        .collect();
    assert_eq!(recent, vec!["api-rs", "q4-kpi"]);
    let by_kind = store.search_artifacts("mermaid", 10).unwrap();
    assert_eq!(
        by_kind.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
        vec!["auth-flow"]
    );
    let by_lang = store.search_artifacts("RUST", 10).unwrap();
    assert_eq!(
        by_lang.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
        vec!["api-rs"]
    );
    let by_wildcard = store.search_artifacts("100%", 10).unwrap();
    assert_eq!(
        by_wildcard
            .iter()
            .map(|a| a.id.as_str())
            .collect::<Vec<_>>(),
        vec!["q4-kpi"]
    );
    let by_unicode = store.search_artifacts("École", 10).unwrap();
    assert_eq!(
        by_unicode.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
        vec!["q4-kpi"]
    );
    store
        .create_artifact(&CreateArtifactInput {
            id: "newer-hidden".into(),
            chat_id: "c2".into(),
            title: "Hidden".into(),
            now_ms: 900,
            ..plan()
        })
        .unwrap();
    let skip_hidden = store
        .search_artifacts_filtered("", 1, |_, chat| chat != "c2")
        .unwrap();
    assert_eq!(skip_hidden.len(), 1);
    assert_eq!(skip_hidden[0].id, "api-rs");
    let moved = store.move_chat("p1", "p2", "c1").unwrap();
    assert_eq!(moved, 3);
    assert!(store.list_artifacts("p1", "c1").unwrap().is_empty());
    assert_eq!(store.list_artifacts("p2", "c1").unwrap().len(), 3);
    assert!(
        root.join("artifacts")
            .join("p2")
            .join("c1")
            .join("q4-kpi.json")
            .exists()
    );
    store
        .create_artifact(&CreateArtifactInput {
            id: "needle-old".into(),
            project_id: "p3".into(),
            chat_id: "old".into(),
            title: "Ancient Needle".into(),
            now_ms: 1,
            ..plan()
        })
        .unwrap();
    for i in 0..505 {
        let chat_idx = i / 100;
        let art_idx = i % 100;
        store
            .create_artifact(&CreateArtifactInput {
                id: format!("fill-{art_idx}"),
                project_id: "p3".into(),
                chat_id: format!("fill-chat-{chat_idx}"),
                title: format!("Filler {i}"),
                now_ms: 1000 + i as i64,
                ..plan()
            })
            .unwrap();
    }
    let found_old = store
        .search_artifacts_filtered("Ancient Needle", 5, |p, _| p == "p3")
        .unwrap();
    assert_eq!(
        found_old.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
        vec!["needle-old"]
    );
}
