use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool, atomic::Ordering},
    time::{Duration, Instant, SystemTime},
};

use sage_core::error::AppResult;
use sage_domain::{file_operations::GitFileMutationAction, resource::ResourceRef};
use sage_test_support::{temp_dir::TestTempDir, test_wait};
use sage_workspace::Workspace;

use crate::{
    GitProcessPolicy,
    cli::run_git_with_policy,
    process::{GitRootAuthority, run_cancellable, trust_repository_config_for_test},
    test_fixture::{git, git_stdout},
};

fn repository_with_a_slow_filter() -> (TestTempDir, PathBuf, PathBuf) {
    let base = TestTempDir::new_canonical("sage-git-lock");
    let (main, linked) = (base.join("main"), base.join("linked"));
    fs::create_dir_all(&main).unwrap();
    git(&main, &["init", "-q"]);
    git(&main, &["config", "user.email", "sage@example.invalid"]);
    git(&main, &["config", "user.name", "Sage Test"]);
    fs::write(main.join(".gitattributes"), "*.slow filter=slow\n").unwrap();
    git(&main, &["add", "."]);
    git(&main, &["commit", "-qm", "seed"]);
    git(&main, &["worktree", "add", "-q", "../linked"]);
    let clean = "echo > filtering; sleep 100";
    git(&main, &["config", "filter.slow.clean", clean]);
    for root in [&main, &linked] {
        fs::write(root.join("a.slow"), "slow\n").unwrap();
        fs::write(root.join("b.txt"), "quick\n").unwrap();
    }
    (base, main, linked)
}

fn index_lock(root: &Path) -> PathBuf {
    root.join(git_stdout(root, &["rev-parse", "--git-path", "index.lock"]).trim())
}

fn stop_while_filtering(root: &Path, args: &[&str]) {
    trust_repository_config_for_test(root);
    let stop = Arc::new(AtomicBool::new(false));
    let filtering = root.join("filtering");
    std::thread::scope(|scope| {
        scope.spawn(|| {
            test_wait::until("the slow filter", || filtering.exists());
            stop.store(true, Ordering::Release);
        });
        let stopped = test_wait::guarded(
            "a stopped Git",
            run_cancellable(root, args, 1024, None, Arc::clone(&stop)),
        );
        assert!(stopped.is_err());
    });
}

fn stage(root: &Path) -> AppResult<usize> {
    let workspace = Workspace::open("project", "root", root).unwrap();
    let resource = ResourceRef {
        root_id: "root".into(),
        relative_path: "b.txt".into(),
    };
    test_wait::guarded(
        "staging",
        crate::batch::mutate_paths(&workspace, &[resource], GitFileMutationAction::Stage),
    )
}

#[test]
fn a_git_that_sage_stopped_does_not_block_the_next_change() {
    let (_base, main, linked) = repository_with_a_slow_filter();
    for root in [main, linked] {
        stop_while_filtering(&root, &["add", "a.slow"]);
        assert!(!index_lock(&root).exists());
        stage(&root).unwrap();
    }
}

#[test]
fn a_git_that_took_too_long_says_so_in_plain_words() {
    let (_base, main, _) = repository_with_a_slow_filter();
    trust_repository_config_for_test(&main);
    let limit = Duration::from_secs(2);
    let stopped = |args: &[&str], policy| {
        let slow = run_git_with_policy(&main, args, 1024, policy);
        test_wait::guarded("a slow Git", slow).err().unwrap()
    };
    let error = stopped(&["add", "a.slow"], GitProcessPolicy::mutation(limit));
    assert!(error.to_string().contains("terminated"), "{error}");
    let words = "Git took longer than 2 seconds, so Sage stopped it. Part of it may already be done. Check before you try again.";
    assert_eq!(error.public_message(), words);
    assert_eq!(crate::public_error::commit(&error), words);

    let reading = ["hash-object", "--path=a.slow", "a.slow"];
    let error = stopped(&reading, GitProcessPolicy::read(limit));
    let words = "Git took longer than 2 seconds, so Sage stopped it. Try again.";
    assert_eq!(error.public_message(), words);
}

#[test]
fn the_lock_of_another_program_stays_and_is_named() {
    let (_base, _, linked) = repository_with_a_slow_filter();
    let lock = index_lock(&linked);
    fs::write(&lock, "theirs").unwrap();
    stop_while_filtering(&linked, &["hash-object", "--path=a.slow", "a.slow"]);
    assert_eq!(fs::read_to_string(&lock).unwrap(), "theirs");
    let staging = stage(&linked).unwrap_err().public_message();
    assert!(staging.contains("Another Git program"), "{staging}");
    assert!(staging.contains("linked/index.lock"), "{staging}");
}

#[test]
fn a_read_waits_for_the_lock_of_a_working_git_but_not_for_an_old_one() {
    let (_base, main, linked) = repository_with_a_slow_filter();
    for root in [main, linked] {
        trust_repository_config_for_test(&root);
        let lock = fs::File::create(index_lock(&root)).unwrap();
        let read = || {
            let started = Instant::now();
            let policy = GitProcessPolicy::read(Duration::from_secs(30));
            let head = run_git_with_policy(&root, &["rev-parse", "HEAD"], 1024, policy);
            assert!(test_wait::guarded("a read", head).unwrap().status.success());
            started.elapsed()
        };
        std::thread::scope(|scope| {
            let waiting = scope.spawn(read);
            std::thread::sleep(Duration::from_millis(500));
            fs::rename(index_lock(&root), root.join("moved")).unwrap();
            let waited = waiting.join().unwrap();
            assert!(waited >= Duration::from_millis(500), "{waited:?}");
        });
        fs::rename(root.join("moved"), index_lock(&root)).unwrap();
        lock.set_modified(SystemTime::now() - Duration::from_secs(60))
            .unwrap();
        let waited = read();
        assert!(waited < Duration::from_secs(2), "{waited:?}");
    }
}

#[test]
fn another_git_can_replace_head_while_sage_keeps_the_folder_from_being_renamed() {
    let (base, main, linked) = repository_with_a_slow_filter();
    for root in [linked, main] {
        let workspace = Workspace::open("project", "root", &root).unwrap();
        let reading = GitRootAuthority::acquire(&workspace).unwrap();
        for round in 0..3 {
            git(&root, &["switch", "-q", "--detach"]);
            git(&root, &["switch", "-q", "-C", &format!("round-{round}")]);
        }
        #[cfg(windows)]
        assert!(fs::rename(&root, base.join("renamed")).is_err());
        drop(reading);
        fs::rename(&root, base.join("renamed")).unwrap();
        fs::rename(base.join("renamed"), &root).unwrap();
    }
}
