use std::{
    fs,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use sage_test_support::{
    factories::{init_fixture_git_repo, run_fixture_git},
    temp_dir::TestTempDir,
};
use sage_workspace_notify::{
    WorkspaceNotifyBatch, WorkspaceNotifyNotice, cancel_all_workspace_watches,
    watch_workspace_notify,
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

    // Allow the background folder watcher thread to arm before creating the file.
    std::thread::sleep(Duration::from_millis(100));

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
