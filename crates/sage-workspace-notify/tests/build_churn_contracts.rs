use std::{
    fs,
    path::{Path, PathBuf},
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

fn start_watch(
    pid: &str,
    rid: &str,
    path: PathBuf,
) -> Result<(u32, mpsc::Receiver<WorkspaceNotifyBatch>), String> {
    let (tx, rx) = mpsc::sync_channel::<WorkspaceNotifyBatch>(64);
    let bind = json!({ "stamp": { "projectId": pid, "projectGeneration": 1, "transitionEpoch": 1 }, "roots": [{ "rootId": rid }] });
    let r = rid.to_owned();
    let gen_id = watch_workspace_notify(
        &bind,
        move |_, _| Ok(vec![(r.clone(), path.clone())]),
        Arc::new(move |b| {
            let _ = tx.send(b);
        }),
    )
    .map_err(|e| format!("{e:?}"))?;
    Ok((gen_id, rx))
}

fn init_git(
    name: &str,
    dirs: &[&str],
    files: &[(&str, &str)],
    add: &[&str],
) -> (TestTempDir, PathBuf) {
    let dir = TestTempDir::new(name);
    let root = dir.canonicalize().expect("canonical temp root");
    init_fixture_git_repo(&root);
    for d in dirs {
        fs::create_dir_all(root.join(d)).unwrap();
    }
    for (p, body) in files {
        fs::write(root.join(p), body).unwrap();
    }
    run_fixture_git(&root, &[&["add"], add].concat());
    run_fixture_git(&root, &["commit", "-q", "-m", "init"]);
    (dir, root)
}

fn collect(
    rx: &mpsc::Receiver<WorkspaceNotifyBatch>,
    dur: Duration,
    mut done: impl FnMut(&[WorkspaceNotifyNotice]) -> bool,
) -> Vec<WorkspaceNotifyNotice> {
    let (mut notices, deadline) = (Vec::new(), Instant::now() + dur);
    while Instant::now() < deadline {
        if let Ok(b) = rx.recv_timeout(Duration::from_millis(100)) {
            notices.extend(b.notices);
            if done(&notices) {
                break;
            }
        }
    }
    notices
}

fn has_n(ns: &[WorkspaceNotifyNotice], rel: &str, kind: &str) -> bool {
    ns.iter().any(|n| n.relative_path == rel && n.kind == kind)
}

fn query_idx(pid: &str, rid: &str, root: &Path, text: &str, focus: bool) -> (Vec<String>, bool) {
    if focus {
        path_index::focus_project(pid);
    }
    let inputs = IndexInputs {
        project_id: pid.into(),
        roots: vec![(rid.into(), root.to_path_buf())],
        use_ignore_files: true,
        files_exclude: Vec::new(),
        global_excludes: None,
    };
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
            results.into_iter().map(|r| r.relative_path).collect(),
            readied.built,
        ),
        Outcome::Superseded => panic!("query unexpectedly superseded"),
    }
}

#[test]
fn build_churn_in_ignored_dirs_suppresses_repository_notices_while_tracked_edits_trigger_them() {
    let _guard = WATCH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, root) = init_git(
        "sage-notify-churn",
        &["src", "target/debug", "dist"],
        &[
            (".gitignore", "target/\ndist/\n"),
            ("src/main.rs", "fn main() {}\n"),
        ],
        &[".gitignore", "src/main.rs"],
    );
    let (_, rx) = start_watch("proj-churn", "root-1", root.clone()).expect("start watch");

    for idx in 0..16 {
        fs::write(
            root.join(format!("target/debug/out-{idx}.rlib")),
            format!("bin-{idx}"),
        )
        .unwrap();
        fs::write(root.join(format!("dist/chunk-{idx}.js")), "js").unwrap();
    }

    let churn = collect(&rx, Duration::from_millis(800), |_| false);
    assert!(
        churn
            .iter()
            .any(|n| n.kind != "repository" && n.git_relevant == Some(false)),
        "ignored build churn emits listing notice"
    );
    assert!(
        !churn.iter().any(|n| n.kind == "repository"),
        "ignored build churn must not trigger git repository refresh"
    );

    fs::write(root.join("src/main.rs"), "fn main() { let _x = 1; }\n").unwrap();
    let notices = collect(&rx, Duration::from_secs(3), |ns| {
        has_n(ns, "src/main.rs", "repository")
    });
    assert!(
        has_n(&notices, "src/main.rs", "repository"),
        "tracked edit missing repository notice: {notices:?}"
    );
    cancel_all_workspace_watches();
}

#[test]
fn creating_and_writing_new_tracked_file_in_one_batch_preserves_created_kind() {
    let _guard = WATCH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, root) = init_git(
        "sage-notify-create-write",
        &["src"],
        &[("src/main.rs", "export const init = 0;\n")],
        &["src/main.rs"],
    );
    let (_, rx) = start_watch("proj-create", "root-1", root.clone()).expect("start watch");

    let tracked = root.join("src/churn_tracked.ts");
    fs::write(&tracked, "export const a = 1;\n").unwrap();
    fs::write(&tracked, "export const a = 2;\n").unwrap();

    let notices = collect(&rx, Duration::from_secs(3), |ns| {
        ns.iter()
            .any(|n| n.relative_path == "src/churn_tracked.ts" && n.kind != "repository")
    });
    let kinds: Vec<_> = notices
        .iter()
        .filter(|n| n.relative_path == "src/churn_tracked.ts" && n.kind != "repository")
        .map(|n| n.kind.as_str())
        .collect();
    assert_eq!(
        kinds.first().copied(),
        Some("created"),
        "expected 'created' not 'changed': {kinds:?}"
    );
    cancel_all_workspace_watches();
}

#[test]
fn tracked_build_folder_emits_created_and_repository_notices_when_not_ignored() {
    let _guard = WATCH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, root) = init_git(
        "sage-notify-tracked-build",
        &["scripts/build"],
        &[
            (".gitignore", "target/\n"),
            ("scripts/build/init.ts", "export {};\n"),
        ],
        &[".gitignore", "scripts/build/init.ts"],
    );
    let (_, rx) = start_watch("proj-tracked-build", "root-1", root.clone()).expect("start watch");

    fs::write(
        root.join("scripts/build/new_tool.ts"),
        "export const x = 1;\n",
    )
    .unwrap();

    let notices = collect(&rx, Duration::from_secs(3), |ns| {
        has_n(ns, "scripts/build/new_tool.ts", "created")
            && has_n(ns, "scripts/build/new_tool.ts", "repository")
    });
    for kind in ["created", "repository"] {
        assert!(
            has_n(&notices, "scripts/build/new_tool.ts", kind),
            "missing '{kind}' notice: {notices:?}"
        );
    }
    assert!(
        !notices.iter().any(|n| n.kind == "ignored"),
        "tracked build/ collapsed into ignored: {notices:?}"
    );
    cancel_all_workspace_watches();
}

#[test]
fn unwatch_and_rewatch_invalidates_path_index_across_project_switches() {
    let _guard = WATCH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TestTempDir::new("sage-notify-aba-index");
    let root = dir.canonicalize().expect("canonical temp root");
    fs::write(root.join("a_initial.rs"), "pub fn initial() {}\n").unwrap();

    let (gen1, _) = start_watch("proj-aba", "root-a", root.clone()).expect("start watch 1");
    let (hits, built) = query_idx("proj-aba", "root-a", &root, "a_initial", false);
    assert!(built && hits == ["a_initial.rs"]);

    // Switch A -> B (unwatch A), mutate disk, then B -> A within 180s (rewatch A).
    apply_unwatch_if_generation("proj-aba", gen1).unwrap();
    fs::remove_file(root.join("a_initial.rs")).unwrap();
    fs::write(root.join("a_added_while_away.rs"), "pub fn added() {}\n").unwrap();
    let _gen2 = start_watch("proj-aba", "root-a", root.clone()).expect("start watch 2");

    let (old_hits, rebuilt) = query_idx("proj-aba", "root-a", &root, "a_initial", false);
    assert!(rebuilt, "rewatch must invalidate stale cached index");
    assert!(
        old_hits.is_empty(),
        "deleted file must not remain in Quick Open"
    );

    let (new_hits, built_again) =
        query_idx("proj-aba", "root-a", &root, "a_added_while_away", false);
    assert!(!built_again && new_hits == ["a_added_while_away.rs"]);

    cancel_all_workspace_watches();
    path_index::forget_project("proj-aba");
}

#[test]
fn healthy_watches_keep_multi_project_lru_hits_while_failed_watch_expires() {
    let _guard = WATCH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir_a, dir_b) = (
        TestTempDir::new("sage-notify-healthy-a"),
        TestTempDir::new("sage-notify-healthy-b"),
    );
    let (root_a, root_b) = (dir_a.canonicalize().unwrap(), dir_b.canonicalize().unwrap());
    fs::write(root_a.join("alpha.rs"), "pub fn a() {}\n").unwrap();
    fs::write(root_b.join("beta.rs"), "pub fn b() {}\n").unwrap();

    start_watch("proj-healthy-a", "ra", root_a.clone()).unwrap();
    assert!(query_idx("proj-healthy-a", "ra", &root_a, "alpha", true).1);
    start_watch("proj-healthy-b", "rb", root_b.clone()).unwrap();
    assert!(query_idx("proj-healthy-b", "rb", &root_b, "beta", true).1);

    // Returning to A while A's watch stayed healthy serves from LRU cache without re-walk.
    let (hits, rebuilt_a) = query_idx("proj-healthy-a", "ra", &root_a, "alpha", true);
    assert!(!rebuilt_a && hits == ["alpha.rs"]);

    // If a watch fails to start, repeated queries do not keep a stale index alive indefinitely.
    assert!(start_watch("proj-healthy-a", "ra", root_a.join("missing_dir")).is_err());
    assert!(query_idx("proj-healthy-a", "ra", &root_a, "alpha", true).1);
    fs::write(root_a.join("gamma_new.rs"), "pub fn g() {}\n").unwrap();
    for _ in 0..5 {
        let _ = query_idx("proj-healthy-a", "ra", &root_a, "alpha", true);
        std::thread::sleep(Duration::from_millis(450));
    }
    let (gamma_hits, rebuilt_after_fail) =
        query_idx("proj-healthy-a", "ra", &root_a, "gamma_new", true);
    assert!(rebuilt_after_fail && gamma_hits == ["gamma_new.rs"]);

    cancel_all_workspace_watches();
    path_index::forget_project("proj-healthy-a");
    path_index::forget_project("proj-healthy-b");
}

#[cfg(target_os = "linux")]
#[test]
fn linux_ignored_target_skips_inotify_budget_while_tracked_build_and_unignore_rewatch_work() {
    use sage_workspace_notify::is_watch_complete;

    let _guard = WATCH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, root) = init_git(
        "sage-notify-linux-ws9",
        &["scripts/build", "ignored_later/sub"],
        &[
            (".gitignore", "target/\nignored_later/\n"),
            ("scripts/build/init.ts", "export {};\n"),
            ("ignored_later/sub/keep.ts", "export {};\n"),
        ],
        &[".gitignore", "scripts/build/init.ts"],
    );
    for g in 0..42 {
        let group = root.join(format!("target/g{g:02}"));
        fs::create_dir_all(&group).unwrap();
        for d in 0..100 {
            fs::create_dir(group.join(format!("d{d:02}"))).unwrap();
        }
    }

    let (gen_id, rx) = start_watch("proj-linux-ws9", "root-1", root.clone()).expect("start watch");
    assert!(
        is_watch_complete("proj-linux-ws9", gen_id),
        "ignored target/ with >4096 subdirs must not exhaust watch cap"
    );

    fs::write(
        root.join("scripts/build/new_tool.ts"),
        "export const ok = true;\n",
    )
    .unwrap();
    let notices = collect(&rx, Duration::from_secs(3), |ns| {
        has_n(ns, "scripts/build/new_tool.ts", "created")
            && has_n(ns, "scripts/build/new_tool.ts", "repository")
    });
    assert!(has_n(&notices, "scripts/build/new_tool.ts", "created"));
    assert!(has_n(&notices, "scripts/build/new_tool.ts", "repository"));

    fs::write(root.join(".gitignore"), "target/\n").unwrap();
    let gitignore_notices = collect(&rx, Duration::from_secs(3), |ns| {
        has_n(ns, ".gitignore", "changed")
    });
    assert!(has_n(&gitignore_notices, ".gitignore", "changed"));

    fs::write(root.join("ignored_later/sub/after.ts"), "export {};\n").unwrap();
    let unignored = collect(&rx, Duration::from_secs(3), |ns| {
        has_n(ns, "ignored_later/sub/after.ts", "created")
    });
    assert!(
        has_n(&unignored, "ignored_later/sub/after.ts", "created"),
        "unignored dir should gain inotify watch after .gitignore change: {unignored:?}"
    );

    cancel_all_workspace_watches();
}

#[cfg(target_os = "linux")]
#[test]
fn linux_watches_ignored_dir_with_tracked_files_and_reloads_on_git_info_exclude() {
    let _guard = WATCH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, root) = init_git(
        "sage-notify-linux-1259",
        &["ignored_tracked/sub", "excluded_dir/sub"],
        &[
            (".gitignore", "ignored_tracked/\n"),
            ("ignored_tracked/sub/pinned.rs", "pub fn a() {}\n"),
            ("excluded_dir/sub/keep.rs", "pub fn b() {}\n"),
        ],
        &[".gitignore"],
    );
    run_fixture_git(&root, &["add", "-f", "ignored_tracked/sub/pinned.rs"]);
    run_fixture_git(&root, &["commit", "-q", "-m", "track ignored file"]);
    fs::write(root.join(".git/info/exclude"), "excluded_dir/\n").unwrap();

    let (_gen_id, rx) =
        start_watch("proj-linux-1259", "root-1", root.clone()).expect("start watch");

    fs::write(
        root.join("ignored_tracked/sub/pinned.rs"),
        "pub fn a() { let _ = 1; }\n",
    )
    .unwrap();
    let tracked_notices = collect(&rx, Duration::from_secs(3), |ns| {
        has_n(ns, "ignored_tracked/sub/pinned.rs", "repository")
    });
    assert!(
        has_n(
            &tracked_notices,
            "ignored_tracked/sub/pinned.rs",
            "repository"
        ),
        "tracked file inside ignored dir must still trigger repository notice: {tracked_notices:?}"
    );

    fs::write(root.join(".git/info/exclude"), "").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    fs::write(root.join("excluded_dir/sub/added.rs"), "pub fn c() {}\n").unwrap();
    let unexcluded = collect(&rx, Duration::from_secs(3), |ns| {
        has_n(ns, "excluded_dir/sub/added.rs", "created")
    });
    assert!(
        has_n(&unexcluded, "excluded_dir/sub/added.rs", "created"),
        "clearing .git/info/exclude must reload ignore rules and watch subdirs: {unexcluded:?}"
    );

    cancel_all_workspace_watches();
}
