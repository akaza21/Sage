//! Performance and admission contracts:
//! 1. >16 KiB of changed paths in `numstat_for_paths` keeps its filter without dropping stats.
//! 2. Boolean `core.fsmonitor=true` is admitted while hook command strings are forced `false`.
//! 3. `in_progress` detects merge and rebase state across main and linked worktrees.
//! 4. `project_status` over 12 roots handles concurrency cap and returns every root.

use sage_git::{MAX_STATUS_CHANGES, project_status, run_git, status};
use sage_test_support::temp_dir::TestTempDir;

use crate::support::{Repository, open};

#[test]
fn long_paths_past_16kib_keep_numstat_filter() {
    let prefix = "deep_directory_segment_for_pathspec_limit_testing_0123456789";
    let paths: Vec<String> = (0..MAX_STATUS_CHANGES)
        .map(|i| format!("{prefix}/sub_{i:03}/file_entry_{i:03}.txt"))
        .collect();
    assert!(paths.iter().map(|p| p.len() + 1).sum::<usize>() > 16 * 1024);

    let repo = Repository::unborn();
    for path in &paths {
        std::fs::create_dir_all(repo.path(path).parent().unwrap()).unwrap();
        repo.write(path, "one\n");
    }
    repo.commit("seed");
    for path in &paths {
        repo.write(path, "one\ntwo\n");
    }
    let result = repo.run(status(&repo.workspace)).unwrap();
    assert_eq!(result.changes.len(), MAX_STATUS_CHANGES);
    assert!(
        result
            .changes
            .iter()
            .all(|c| c.additions == Some(1) && c.deletions == Some(0))
    );
}

#[test]
fn boolean_fsmonitor_true_is_admitted_while_command_strings_are_forced_false() {
    let allowed = Repository::with(&[("a.txt", b"one\n")]);
    allowed.git(&["config", "core.fsmonitor", "true"]);
    assert!(allowed.run(status(&allowed.workspace)).is_ok());
    let out = allowed
        .run(run_git(
            allowed.root(),
            &["config", "--get", "core.fsmonitor"],
            256,
        ))
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "true");
    let _ = std::process::Command::new("git")
        .current_dir(allowed.root())
        .args(["fsmonitor--daemon", "stop"])
        .output();

    let hooked = Repository::with(&[("a.txt", b"one\n")]);
    let sentinel = hooked.path("fsmonitor-ran");
    let script = hooked.path("hook.sh");
    let line = format!(
        "#!/bin/sh\necho ran > \"{}\"\n",
        sentinel.to_string_lossy().replace('\\', "/")
    );
    sage_test_support::test_executable::write(&script, line).unwrap();
    hooked.git(&[
        "config",
        "core.fsmonitor",
        &format!("\"{}\"", script.to_string_lossy().replace('\\', "/")),
    ]);
    assert!(hooked.run(status(&hooked.workspace)).is_ok());
    assert!(!sentinel.exists());
    let forced = hooked
        .run(run_git(
            hooked.root(),
            &["config", "--get", "core.fsmonitor"],
            256,
        ))
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&forced.stdout).trim(), "false");
}

#[test]
fn in_progress_markers_detect_merge_and_rebase_in_main_and_linked_worktree() {
    let base = TestTempDir::new("sage-git-in-progress");
    let repo = Repository::with(&[("a.txt", b"base\n")]);
    repo.git(&["switch", "-q", "-c", "side"]);
    repo.write("a.txt", "side\n");
    repo.commit("side");
    repo.git(&["switch", "-q", "main"]);
    repo.write("a.txt", "main\n");
    repo.commit("main");

    let wt = sage_core::win32_path::simplified(&base.join("linked-wt"));
    repo.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "wt-branch",
        wt.to_str().unwrap(),
        "main",
    ]);
    let wt_ws = open(&wt);
    let run_raw = |dir, args: &[&str]| {
        let _ = std::process::Command::new("git")
            .current_dir(dir)
            .args(args)
            .output();
    };
    for (dir, ws) in [(repo.root(), &repo.workspace), (wt.as_path(), &wt_ws)] {
        run_raw(dir, &["merge", "-q", "side"]);
        let merged = repo.run(status(ws)).unwrap();
        assert!(merged.merge_in_progress && !merged.rebase_in_progress);
        run_raw(dir, &["merge", "--abort"]);
    }
    run_raw(wt.as_path(), &["rebase", "-q", "side"]);
    let rebased = repo.run(status(&wt_ws)).unwrap();
    assert!(rebased.rebase_in_progress && !rebased.merge_in_progress);
    run_raw(wt.as_path(), &["rebase", "--abort"]);
}

#[test]
fn project_status_handles_twelve_roots_under_concurrency_cap() {
    let repos: Vec<Repository> = (0..12)
        .map(|i| {
            let repo = Repository::with(&[("f.txt", b"seed\n")]);
            repo.write("f.txt", format!("changed-{i}\n"));
            repo
        })
        .collect();
    let inputs = repos
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let id = format!("root-{i:02}");
            let ws = sage_workspace::Workspace::open("project", &id, r.root()).unwrap();
            (id, Ok(ws))
        })
        .collect();
    let result = repos[0].run(project_status(inputs));
    assert_eq!(result.roots.len(), 12);
    for (i, root) in result.roots.iter().enumerate() {
        assert_eq!(
            (
                root.root_id.as_str(),
                root.state.as_str(),
                root.changes.len()
            ),
            (format!("root-{i:02}").as_str(), "repository", 1)
        );
    }
}
