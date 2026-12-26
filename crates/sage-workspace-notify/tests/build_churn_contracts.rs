use std::{
    fs,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use sage_test_support::{
    factories::{init_fixture_git_repo, run_fixture_git},
    temp_dir::TestTempDir,
};
use sage_workspace::path_index::{
    self, IndexInputs,
    query::{Outcome, QuickOpenQuery},
};
use sage_workspace_notify::{
    WorkspaceNotifyBatch, WorkspaceNotifyNotice, apply_unwatch_if_generation,
    cancel_all_workspace_watches, watch_workspace_notify,
};
use serde_json::json;

static WATCH_TEST_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn build_churn_in_ignored_dirs_suppresses_repository_notices_while_tracked_edits_trigger_them() {
    let _guard = WATCH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TestTempDir::new("sage-notify-churn");
    let canonical = dir.canonicalize().expect("canonical temp root");
    init_fixture_git_repo(&canonical);
    fs::create_dir_all(canonical.join("src")).unwrap();
    fs::create_dir_all(canonical.join("target/debug")).unwrap();
    fs::create_dir_all(canonical.join("dist")).unwrap();
    fs::write(canonical.join(".gitignore"), "target/\ndist/\n").unwrap();
    fs::write(canonical.join("src/main.rs"), "fn main() {}\n").unwrap();
    run_fixture_git(&canonical, &["add", ".gitignore", "src/main.rs"]);
    run_fixture_git(&canonical, &["commit", "-q", "-m", "init"]);

    let (tx, rx) = mpsc::sync_channel::<WorkspaceNotifyBatch>(64);
    let bind = json!({
        "stamp": { "projectId": "proj-churn", "projectGeneration": 1, "transitionEpoch": 1 },
        "roots": [{ "rootId": "root-1" }]
    });
    watch_workspace_notify(
        &bind,
        |_, _| Ok(vec![("root-1".into(), canonical.clone())]),
        Arc::new(move |batch| {
            let _ = tx.send(batch);
        }),
    )
    .expect("start workspace notify");

    for idx in 0..16 {
        fs::write(
            canonical.join(format!("target/debug/out-{idx}.rlib")),
            format!("bin-{idx}"),
        )
        .unwrap();
        fs::write(canonical.join(format!("dist/chunk-{idx}.js")), "js").unwrap();
    }

    let mut saw_listing = false;
    let mut saw_repo = false;
    let settle_until = Instant::now() + Duration::from_millis(800);
    while Instant::now() < settle_until {
        if let Ok(batch) = rx.recv_timeout(Duration::from_millis(100)) {
            for notice in batch.notices {
                if notice.kind == "repository" {
                    saw_repo = true;
                } else if notice.git_relevant == Some(false) {
                    saw_listing = true;
                }
            }
        }
    }
    assert!(saw_listing, "ignored build churn emits listing notice");
    assert!(
        !saw_repo,
        "ignored build churn must not trigger git repository refresh"
    );

    fs::write(canonical.join("src/main.rs"), "fn main() { let _x = 1; }\n").unwrap();
    let mut notices: Vec<WorkspaceNotifyNotice> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Ok(batch) = rx.recv_timeout(Duration::from_millis(100)) {
            notices.extend(batch.notices);
            if notices
                .iter()
                .any(|n| n.kind == "repository" && n.relative_path == "src/main.rs")
            {
                break;
            }
        }
    }
    assert!(
        notices
            .iter()
            .any(|n| n.kind == "repository" && n.relative_path == "src/main.rs"),
        "tracked source edit must emit repository notice, got {notices:?}"
    );
    cancel_all_workspace_watches();
}

#[test]
fn creating_and_writing_new_tracked_file_in_one_batch_preserves_created_kind() {
    let _guard = WATCH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TestTempDir::new("sage-notify-create-write");
    let canonical = dir.canonicalize().expect("canonical temp root");
    init_fixture_git_repo(&canonical);
    fs::create_dir_all(canonical.join("src")).unwrap();
    fs::write(canonical.join("src/main.rs"), "export const init = 0;\n").unwrap();
    run_fixture_git(&canonical, &["add", "src/main.rs"]);
    run_fixture_git(&canonical, &["commit", "-q", "-m", "init"]);

    let (tx, rx) = mpsc::sync_channel::<WorkspaceNotifyBatch>(64);
    let bind = json!({
        "stamp": { "projectId": "proj-create", "projectGeneration": 1, "transitionEpoch": 1 },
        "roots": [{ "rootId": "root-1" }]
    });
    watch_workspace_notify(
        &bind,
        |_, _| Ok(vec![("root-1".into(), canonical.clone())]),
        Arc::new(move |batch| {
            let _ = tx.send(batch);
        }),
    )
    .expect("start workspace notify");

    let tracked = canonical.join("src/churn_tracked.ts");
    fs::write(&tracked, "export const a = 1;\n").unwrap();
    fs::write(&tracked, "export const a = 2;\n").unwrap();

    let mut listing_kinds = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Ok(batch) = rx.recv_timeout(Duration::from_millis(100)) {
            for notice in batch.notices {
                if notice.relative_path == "src/churn_tracked.ts" && notice.kind != "repository" {
                    listing_kinds.push(notice.kind);
                }
            }
            if !listing_kinds.is_empty() {
                break;
            }
        }
    }
    assert_eq!(
        listing_kinds.first().map(String::as_str),
        Some("created"),
        "new tracked file written immediately must deliver 'created' (not 'changed'), got {listing_kinds:?}"
    );
    cancel_all_workspace_watches();
}

#[test]
fn tracked_build_folder_emits_created_and_repository_notices_when_not_ignored() {
    let _guard = WATCH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TestTempDir::new("sage-notify-tracked-build");
    let canonical = dir.canonicalize().expect("canonical temp root");
    init_fixture_git_repo(&canonical);
    fs::create_dir_all(canonical.join("scripts/build")).unwrap();
    fs::write(canonical.join(".gitignore"), "target/\n").unwrap();
    fs::write(canonical.join("scripts/build/init.ts"), "export {};\n").unwrap();
    run_fixture_git(&canonical, &["add", ".gitignore", "scripts/build/init.ts"]);
    run_fixture_git(&canonical, &["commit", "-q", "-m", "init"]);

    let (tx, rx) = mpsc::sync_channel::<WorkspaceNotifyBatch>(64);
    let bind = json!({
        "stamp": { "projectId": "proj-tracked-build", "projectGeneration": 1, "transitionEpoch": 1 },
        "roots": [{ "rootId": "root-1" }]
    });
    watch_workspace_notify(
        &bind,
        |_, _| Ok(vec![("root-1".into(), canonical.clone())]),
        Arc::new(move |batch| {
            let _ = tx.send(batch);
        }),
    )
    .expect("start workspace notify");

    fs::write(
        canonical.join("scripts/build/new_tool.ts"),
        "export const x = 1;\n",
    )
    .unwrap();

    let mut notices: Vec<WorkspaceNotifyNotice> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Ok(batch) = rx.recv_timeout(Duration::from_millis(100)) {
            notices.extend(batch.notices);
            let saw_created = notices
                .iter()
                .any(|n| n.relative_path == "scripts/build/new_tool.ts" && n.kind == "created");
            let saw_repo = notices
                .iter()
                .any(|n| n.relative_path == "scripts/build/new_tool.ts" && n.kind == "repository");
            if saw_created && saw_repo {
                break;
            }
        }
    }
    assert!(
        notices
            .iter()
            .any(|n| n.relative_path == "scripts/build/new_tool.ts" && n.kind == "created"),
        "tracked build/ file creation must emit 'created' listing notice, got {notices:?}"
    );
    assert!(
        notices
            .iter()
            .any(|n| n.relative_path == "scripts/build/new_tool.ts" && n.kind == "repository"),
        "tracked build/ file creation must emit 'repository' notice, got {notices:?}"
    );
    assert!(
        !notices.iter().any(|n| n.kind == "ignored"),
        "tracked build/ must not be collapsed into 'ignored', got {notices:?}"
    );
    cancel_all_workspace_watches();
}

#[test]
fn unwatch_and_rewatch_invalidates_path_index_across_project_switches() {
    let _guard = WATCH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TestTempDir::new("sage-notify-aba-index");
    let canonical = dir.canonicalize().expect("canonical temp root");
    fs::write(canonical.join("a_initial.rs"), "pub fn initial() {}\n").unwrap();

    let inputs = IndexInputs {
        project_id: "proj-aba".into(),
        roots: vec![("root-a".into(), canonical.clone())],
        use_ignore_files: true,
        files_exclude: Vec::new(),
        global_excludes: None,
    };
    let bind = json!({
        "stamp": { "projectId": "proj-aba", "projectGeneration": 1, "transitionEpoch": 1 },
        "roots": [{ "rootId": "root-a" }]
    });

    let gen1 = watch_workspace_notify(
        &bind,
        |_, _| Ok(vec![("root-a".into(), canonical.clone())]),
        Arc::new(|_| {}),
    )
    .expect("start watch 1");

    let run_query = |text: &str| {
        let q = QuickOpenQuery {
            text,
            limit: 20,
            generation: None,
            session: 1,
            recent: &[],
            browse: false,
        };
        match path_index::query::run(&inputs, &q, path_index::ticket()) {
            Outcome::Ready {
                results, readied, ..
            } => (
                results
                    .into_iter()
                    .map(|r| r.relative_path)
                    .collect::<Vec<_>>(),
                readied.built,
            ),
            Outcome::Superseded => panic!("query unexpectedly superseded"),
        }
    };

    let (hits, built) = run_query("a_initial");
    assert!(built);
    assert_eq!(hits, ["a_initial.rs"]);

    // Switch A -> B (unwatch A).
    apply_unwatch_if_generation("proj-aba", gen1).unwrap();
    fs::remove_file(canonical.join("a_initial.rs")).unwrap();
    fs::write(
        canonical.join("a_added_while_away.rs"),
        "pub fn added() {}\n",
    )
    .unwrap();

    // Switch B -> A within 180s (rewatch A).
    let _gen2 = watch_workspace_notify(
        &bind,
        |_, _| Ok(vec![("root-a".into(), canonical.clone())]),
        Arc::new(|_| {}),
    )
    .expect("start watch 2");

    let (old_hits, rebuilt) = run_query("a_initial");
    assert!(rebuilt, "rewatch must invalidate stale cached index");
    assert!(
        old_hits.is_empty(),
        "deleted file must not remain in Quick Open"
    );

    let (new_hits, built_again) = run_query("a_added_while_away");
    assert!(!built_again);
    assert_eq!(new_hits, ["a_added_while_away.rs"]);

    cancel_all_workspace_watches();
    path_index::forget_project("proj-aba");
}
