//! Continue goes on with a rebase or cherry-pick, or says what is in its way before it starts.

use std::process::Command;

use sage_core::error::AppResult;
use sage_git::conflict::{continue_cherry_pick, continue_rebase};

use crate::support::{Repository, refusal};

type Continue = fn(&Repository) -> AppResult<()>;

/// `main` and `side` both changed `a.txt`, `side` in two commits.
fn diverged() -> Repository {
    let repository = Repository::with(&[("a.txt", b"base\n"), ("b.txt", b"base\n")]);
    repository.git(&["branch", "side"]);
    repository.write("a.txt", "main\n");
    repository.commit("main");
    repository.git(&["switch", "-q", "side"]);
    for text in ["side one\n", "side two\n"] {
        repository.write("a.txt", text);
        repository.commit(text.trim());
    }
    repository
}

fn stop_at_conflict(repository: &Repository, args: &[&str]) {
    let mut git = Command::new("git");
    let git = git.current_dir(repository.root()).args(args);
    let git = git
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_EDITOR", "true");
    assert!(!git.output().unwrap().status.success(), "{args:?}");
    assert!(repository.status().contains("UU a.txt"), "{args:?}");
}

fn resolve(repository: &Repository, text: &str) {
    repository.write("a.txt", text);
    repository.git(&["add", "a.txt"]);
}

#[test]
fn continue_goes_on_until_the_next_conflict_and_drops_a_commit_with_nothing_left() {
    let repository = diverged();
    let rebase = || repository.run(continue_rebase(&repository.workspace));
    stop_at_conflict(&repository, &["rebase", "main"]);
    resolve(&repository, "both\n");
    repository.write("b.txt", "not staged\n");
    assert!(refusal(rebase()).contains("all changes are staged"));
    repository.git(&["restore", "b.txt"]);
    assert!(refusal(rebase()).contains("next commit has conflicts too"));
    resolve(&repository, "both again\n");
    rebase().unwrap();
    assert_eq!(repository.git(&["branch", "--show-current"]), "side\n");

    stop_at_conflict(&repository, &["cherry-pick", "main~1..main", "side~1"]);
    resolve(&repository, "both again\n");
    let pick = || repository.run(continue_cherry_pick(&repository.workspace));
    assert!(refusal(pick()).contains("next commit has conflicts too"));
    resolve(&repository, "both again\n");
    pick().unwrap();
    assert_eq!(repository.status(), "");
    assert_eq!(repository.git(&["log", "-1", "--format=%s"]), "side two\n");
}

#[test]
fn work_that_was_started_with_signing_is_refused_before_it_changes_anything() {
    let checks: [(&[&str], Continue); 3] = [
        (&["rebase", "-S", "main"], |repository| {
            repository.run(continue_rebase(&repository.workspace))
        }),
        (&["rebase", "--apply", "-S", "main"], |repository| {
            repository.run(continue_rebase(&repository.workspace))
        }),
        (&["cherry-pick", "-S", "main", "main~1"], |repository| {
            repository.run(continue_cherry_pick(&repository.workspace))
        }),
    ];
    for (start, go_on) in checks {
        let repository = diverged();
        stop_at_conflict(&repository, start);
        resolve(&repository, "both\n");
        let before = (repository.status(), repository.git(&["rev-parse", "HEAD"]));
        let refused = refusal(go_on(&repository));
        assert!(refused.contains("commit signing"), "{start:?}: {refused}");
        let after = (repository.status(), repository.git(&["rev-parse", "HEAD"]));
        assert_eq!(after, before, "{start:?}");
    }
}
