//! Performance and admission contracts:
//! 1. Scoped vs >16 KiB over-cap `numstat_for_paths` keeps renames intact in one `git diff`.
//! 2. Boolean `core.fsmonitor=true` is admitted on Windows only when a daemon is listening,
//!    while hook command strings are forced `false`.
//! 3. `in_progress` detects merge and rebase state across main and linked worktrees.
//! 4. `project_status` over 12 roots enforces the concurrency cap and returns every root.

use std::time::Duration;

use sage_git::{MAX_STATUS_CHANGES, command_log, project_status, run_git, status};
use sage_test_support::temp_dir::TestTempDir;

use crate::support::{Repository, open};

#[test]
fn long_paths_past_16kib_keep_numstat_filter() {
    let prefix = "deep_directory_segment_for_pathspec_limit_testing_0123456789";
    let mut paths: Vec<String> = (0..MAX_STATUS_CHANGES - 1)
        .map(|i| format!("{prefix}/sub_{i:03}/file_entry_{i:03}.txt"))
        .collect();
    let old_path = format!("{prefix}/000_rename_src/original_long_entry_name_000.txt");
    let new_path = format!("{prefix}/zzz_rename_dst/renamed_long_entry_name_999.txt");
    paths.push(old_path.clone());
    assert!(paths.iter().map(|p| p.len() + 1).sum::<usize>() > 16 * 1024);

    let repo = Repository::unborn();
    for path in &paths {
        std::fs::create_dir_all(repo.path(path).parent().unwrap()).unwrap();
        let body = if path == &old_path {
            "1\n2\n3\n4\n5\n6\n7\n8\n"
        } else {
            "one\n"
        };
        repo.write(path, body);
    }
    repo.commit("seed");

    let log_rx = command_log::subscribe();
    let repo_tag = format!(
        "{}> git diff --numstat",
        repo.root().file_name().unwrap().to_string_lossy()
    );
    let diff_lines = || {
        log_rx
            .borrow()
            .iter()
            .map(ToString::to_string)
            .filter(|line| line.starts_with(&repo_tag))
            .collect::<Vec<_>>()
    };

    // Scoped path (<= 16 KiB): passes `-- <path>` in one `git diff`.
    repo.write(&paths[0], "one\ntwo\n");
    let before_scoped = diff_lines().len();
    let scoped = repo.run(status(&repo.workspace)).unwrap();
    assert_eq!(scoped.changes.len(), 1);
    let scoped_diffs = diff_lines()[before_scoped..].to_vec();
    assert_eq!(scoped_diffs.len(), 1, "{scoped_diffs:?}");
    assert!(scoped_diffs[0].contains(" -- "), "{scoped_diffs:?}");

    // Over-cap (> 16 KiB) with a rename spanning start..end of sorted paths:
    // runs one unfiltered `git diff` (no `--pathspec-from-file`, no chunking).
    for path in &paths[..MAX_STATUS_CHANGES - 1] {
        repo.write(path, "one\ntwo\n");
    }
    std::fs::create_dir_all(repo.path(&new_path).parent().unwrap()).unwrap();
    repo.git(&["mv", &old_path, &new_path]);
    repo.write(&new_path, "1\n2\n3\n4\n5\n6\n7\n8\n9\n");

    let before_over_cap = diff_lines().len();
    let result = repo.run(status(&repo.workspace)).unwrap();
    let over_cap_diffs = diff_lines()[before_over_cap..].to_vec();
    assert_eq!(over_cap_diffs.len(), 1, "{over_cap_diffs:?}");
    assert!(
        !over_cap_diffs[0].contains("--pathspec-from-file") && !over_cap_diffs[0].contains(" -- "),
        "{over_cap_diffs:?}"
    );
    assert_eq!(result.changes.len(), MAX_STATUS_CHANGES);
    let renamed = result
        .changes
        .iter()
        .find(|c| c.resource.relative_path == new_path)
        .expect("renamed entry present");
    assert_eq!((renamed.additions, renamed.deletions), (Some(1), Some(0)));
    assert!(
        result
            .changes
            .iter()
            .all(|c| c.additions == Some(1) && c.deletions == Some(0))
    );
}

#[test]
fn boolean_fsmonitor_true_is_admitted_while_command_strings_are_forced_false() {
    #[cfg(windows)]
    struct StopDaemon<'a>(&'a std::path::Path);
    #[cfg(windows)]
    impl Drop for StopDaemon<'_> {
        fn drop(&mut self) {
            let _ = std::process::Command::new("git")
                .current_dir(self.0)
                .args(["fsmonitor--daemon", "stop"])
                .output();
        }
    }

    let stopped = Repository::with(&[("a.txt", b"one\n")]);
    stopped.git(&["config", "core.fsmonitor", "true"]);
    assert!(stopped.run(status(&stopped.workspace)).is_ok());
    let out = stopped
        .run(run_git(
            stopped.root(),
            &["config", "--get", "core.fsmonitor"],
            256,
        ))
        .unwrap();
    #[cfg(windows)]
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "false");
    #[cfg(not(windows))]
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "true");

    #[cfg(windows)]
    {
        let running = Repository::with(&[("a.txt", b"one\n")]);
        running.git(&["config", "core.fsmonitor", "true"]);
        running.git(&["fsmonitor--daemon", "start"]);
        let _stop = StopDaemon(running.root());
        assert!(running.run(status(&running.workspace)).is_ok());
        let out = running
            .run(run_git(
                running.root(),
                &["config", "--get", "core.fsmonitor"],
                256,
            ))
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "true");
        let daemon_status = std::process::Command::new("git")
            .current_dir(running.root())
            .args(["fsmonitor--daemon", "status"])
            .status()
            .unwrap();
        assert!(daemon_status.success());

        // GIT-2: stopping the daemon drops fsmonitor adoption immediately on failure/TTL,
        // and starting it again re-admits after TTL without any config change.
        running.git(&["fsmonitor--daemon", "stop"]);
        std::thread::sleep(Duration::from_millis(550));
        assert!(running.run(status(&running.workspace)).is_ok());
        let after_stop = running
            .run(run_git(
                running.root(),
                &["config", "--get", "core.fsmonitor"],
                256,
            ))
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&after_stop.stdout).trim(), "false");

        running.git(&["fsmonitor--daemon", "start"]);
        std::thread::sleep(Duration::from_millis(550));
        let after_restart = running
            .run(run_git(
                running.root(),
                &["config", "--get", "core.fsmonitor"],
                256,
            ))
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&after_restart.stdout).trim(),
            "true"
        );
    }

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
        .map(|_| Repository::with(&[("f.txt", b"seed\n")]))
        .collect();
    // Hold the first 4 roots on fresh `index.lock` files; with `MAX_CONCURRENT_ROOTS = 4`,
    // roots 4..11 must block on the semaphore rather than running before the lock is cleared.
    for repo in &repos[..4] {
        std::fs::write(repo.path(".git/index.lock"), "").unwrap();
    }
    let inputs = repos
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let id = format!("root-{i:02}");
            let ws = sage_workspace::Workspace::open("project", &id, r.root()).unwrap();
            (id, Ok(ws))
        })
        .collect();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let log_rx = command_log::subscribe();
    let status_tags: Vec<String> = repos
        .iter()
        .map(|repo| {
            format!(
                "{}> git status",
                repo.root().file_name().unwrap().to_string_lossy()
            )
        })
        .collect();
    let mut lock_waiters = sage_git::process::subscribe_lock_waiters();
    let result = rt.block_on(async {
        let task = tokio::spawn(project_status(inputs));
        tokio::time::timeout(Duration::from_secs(5), lock_waiters.wait_for(|&n| n == 4))
            .await
            .expect("first 4 roots reached index.lock wait")
            .unwrap();
        tokio::task::yield_now().await;
        assert!(
            !log_rx.borrow().iter().any(|line| {
                let text = line.to_string();
                status_tags.iter().any(|tag| text.starts_with(tag))
            }),
            "roots 4..11 must block on MAX_CONCURRENT_ROOTS = 4 while 0..4 hold index.lock"
        );
        for (i, repo) in repos.iter().enumerate() {
            repo.write("f.txt", format!("changed-{i}\n"));
        }
        for repo in &repos[..4] {
            std::fs::remove_file(repo.path(".git/index.lock")).unwrap();
        }
        task.await.unwrap()
    });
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
