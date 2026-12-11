use std::{fs, time::Duration};

use super::*;
use crate::test_fixture::{git, git_stdout};

struct TestRepository {
    _base: sage_test_support::temp_dir::TestTempDir,
    root: std::path::PathBuf,
}

impl TestRepository {
    fn new() -> Self {
        let base = sage_test_support::temp_dir::TestTempDir::new("sage-git-commit");
        let root = base.join("repo");
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["config", "user.email", "sage@example.invalid"]);
        git(&root, &["config", "user.name", "Sage Test"]);
        git(&root, &["config", "core.autocrlf", "false"]);
        Self { _base: base, root }
    }

    fn workspace(&self) -> Workspace {
        Workspace::open("project-a", "root-a", &self.root).unwrap()
    }
}

#[test]
fn commits_only_the_staged_index_with_literal_message_and_unborn_support() {
    let repo = TestRepository::new();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let workspace = repo.workspace();

    // Unborn repository commit
    fs::write(repo.root.join("partial.txt"), "base\n").unwrap();
    git(&repo.root, &["add", "--", "partial.txt"]);
    rt.block_on(commit_staged(&workspace, "first commit"))
        .unwrap();
    assert_eq!(
        git_stdout(&repo.root, &["show", "HEAD:partial.txt"]),
        "base\n"
    );

    // Partial index commit leaves unstaged & untracked untouched
    fs::write(repo.root.join("partial.txt"), "staged\n").unwrap();
    git(&repo.root, &["add", "--", "partial.txt"]);
    fs::write(repo.root.join("partial.txt"), "unstaged\n").unwrap();
    fs::write(repo.root.join("untracked.txt"), "not committed\n").unwrap();

    rt.block_on(commit_staged(
        &workspace,
        "  --allow-empty # literal\n\nUnicode Δ body  ",
    ))
    .unwrap();
    assert_eq!(
        git_stdout(&repo.root, &["show", "HEAD:partial.txt"]),
        "staged\n"
    );
    assert_eq!(
        fs::read_to_string(repo.root.join("partial.txt")).unwrap(),
        "unstaged\n"
    );
    assert!(repo.root.join("untracked.txt").exists());
    assert_eq!(
        git_stdout(&repo.root, &["log", "-1", "--format=%B"]),
        "--allow-empty # literal\n\nUnicode Δ body\n\n"
    );

    // Nothing staged fails closed; zero deadline fails before admission.
    assert!(matches!(
        rt.block_on(commit_staged(&workspace, "empty")),
        Err(AppError::InvalidRequest(_))
    ));
    assert!(matches!(
        rt.block_on(commit_staged_with_timeout(
            &workspace,
            "zero",
            Duration::ZERO
        )),
        Err(AppError::GitEffectUnknown(_))
    ));
}

#[test]
fn accepts_exact_utf8_message_bound_and_rejects_plus_one_blank_and_nul() {
    let exact = "é".repeat(MAX_GIT_COMMIT_MESSAGE_BYTES / 2);
    assert_eq!(normalize_message(&exact).unwrap(), exact);
    for invalid in [format!("{exact}x"), " \t\n ".into(), "bad\0message".into()] {
        assert!(matches!(
            normalize_message(&invalid),
            Err(AppError::InvalidRequest(_))
        ));
    }
}
