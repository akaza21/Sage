use std::fs;

use sage_test_support::temp_dir::TestTempDir;

use super::*;
use crate::{
    process::credential_helpers::HOST_CONFIG_FILES,
    test_fixture::{commit_file, git, git_stdout, init},
};

struct TestRepository {
    _base: TestTempDir,
    root: std::path::PathBuf,
}

impl TestRepository {
    fn new() -> Self {
        let base = TestTempDir::new("sage-git-commit");
        let root = base.join("repo");
        fs::create_dir(&root).unwrap();
        init(&root);
        Self { _base: base, root }
    }

    fn workspace(&self) -> Workspace {
        Workspace::open("project-a", "root-a", &self.root).unwrap()
    }

    fn stage(&self, name: &str, content: &str) {
        fs::write(self.root.join(name), content).unwrap();
        git(&self.root, &["add", "."]);
    }
}

fn block_on<T>(work: impl Future<Output = T>) -> T {
    tokio::runtime::Runtime::new().unwrap().block_on(work)
}

#[test]
fn commits_only_the_staged_index_with_literal_message_and_unborn_support() {
    let repo = TestRepository::new();
    let workspace = repo.workspace();
    let commit = |message: &str| block_on(commit_staged(&workspace, message));

    repo.stage("partial.txt", "base\n");
    commit("first commit").unwrap();
    repo.stage("partial.txt", "staged\n");
    fs::write(repo.root.join("partial.txt"), "unstaged\n").unwrap();
    fs::write(repo.root.join("untracked.txt"), "not committed\n").unwrap();
    let too_long = "é".repeat(MAX_GIT_COMMIT_MESSAGE_BYTES / 2 + 1);
    for invalid in [" \t\n ", "bad\0message", &too_long] {
        assert!(matches!(commit(invalid), Err(AppError::InvalidRequest(_))));
    }
    commit("  --allow-empty # literal\n\nUnicode Δ body  ").unwrap();
    assert_eq!(
        git_stdout(&repo.root, &["show", "HEAD:partial.txt"]),
        "staged\n"
    );
    assert_eq!(
        git_stdout(&repo.root, &["status", "--porcelain"]),
        " M partial.txt\n?? untracked.txt\n"
    );
    assert_eq!(
        git_stdout(&repo.root, &["log", "-1", "--format=%B"]),
        "--allow-empty # literal\n\nUnicode Δ body\n\n"
    );
    assert!(matches!(commit("empty"), Err(AppError::InvalidRequest(_))));
}

#[test]
fn commits_and_reverts_as_the_person_git_would_use() {
    let global = "[user]\nname = Global Person\nemail = global@example.invalid\n";
    let system = "[user]\nname = System\nemail = system@example.invalid\n";
    let work = format!("{global}[includeIf \"gitdir:**/repo/.git\"]\npath = work\n");
    let author = format!("{global}[author]\nemail = author@example.invalid\n");
    let settings = TestTempDir::new("sage-git-persons-settings");
    let as_person = |system: &str, global: &str| {
        [("GIT_CONFIG_SYSTEM", system), ("GIT_CONFIG_GLOBAL", global)].map(|(name, text)| {
            let file = settings.join(name);
            fs::write(&file, text).unwrap();
            (name, file)
        })
    };
    fs::write(
        settings.join("work"),
        "[user]\nemail = work@example.invalid",
    )
    .unwrap();
    let own = ["config", "user.name", "Own"];
    let in_worktree = ["config", "--worktree", "user.email", "tree@example.invalid"];

    for (repository, system, global, expected) in [
        (None, system, global, "Global Person global@example.invalid"),
        (None, system, "", "System system@example.invalid"),
        (None, system, &*work, "Global Person work@example.invalid"),
        (None, "", &*author, "Global Person author@example.invalid"),
        (Some(&own[..]), "", global, "Own global@example.invalid"),
        (
            Some(&in_worktree[..]),
            "",
            &*work,
            "Global Person tree@example.invalid",
        ),
    ] {
        let repo = TestRepository::new();
        let workspace = repo.workspace();
        for text in ["one\n", "two\n", "three\n"] {
            commit_file(&repo.root, "a.txt", text);
        }
        git(&repo.root, &["config", "--unset", "user.name"]);
        git(&repo.root, &["config", "--unset", "user.email"]);
        git(&repo.root, &["config", "extensions.worktreeConfig", "true"]);
        if let Some(setting) = repository {
            git(&repo.root, setting);
        }
        let config = fs::read(repo.root.join(".git/config")).unwrap();

        repo.stage("b.txt", "new\n");
        let person = as_person(system, global);
        block_on(HOST_CONFIG_FILES.scope(person.clone(), commit_staged(&workspace, "b"))).unwrap();
        let author = ["log", "-1", "--format=%an %ae"];
        assert_eq!(git_stdout(&repo.root, &author).trim(), expected);

        let conflict = std::process::Command::new("git")
            .args(["-c", "user.name=x", "-c", "user.email=x@example.invalid"])
            .args(["revert", "HEAD~2"])
            .current_dir(&repo.root)
            .output()
            .unwrap();
        assert!(!conflict.status.success());
        repo.stage("a.txt", "resolved\n");
        let revert = crate::revert::continue_revert(&workspace);
        block_on(HOST_CONFIG_FILES.scope(person, revert)).unwrap();
        assert_eq!(git_stdout(&repo.root, &author).trim(), expected);
        assert_eq!(fs::read(repo.root.join(".git/config")).unwrap(), config);

        repo.stage("b.txt", "newer\n");
        for (unusable, hint) in [("", "--global user."), ("[user", "git config --list")] {
            let commit = commit_staged(&workspace, "c");
            let refused = block_on(HOST_CONFIG_FILES.scope(as_person("", unusable), commit));
            assert!(
                matches!(&refused, Err(AppError::InvalidRequest(m)) if m.contains(hint)),
                "{refused:?}"
            );
        }
    }
}

#[test]
fn a_filter_of_the_person_stops_staging() {
    let repo = TestRepository::new();
    fs::write(repo.root.join(".gitattributes"), "*.key filter=Secret\n").unwrap();
    fs::write(repo.root.join("a.key"), "secret").unwrap();
    let settings = repo.root.with_file_name("settings");
    let resource = repo.workspace().resource("a.key").unwrap();
    for (step, refused) in [("smudge", false), ("clean", true), ("process", true)] {
        fs::write(&settings, format!("[filter \"Secret\"]\n{step} = cat")).unwrap();
        let person =
            ["GIT_CONFIG_SYSTEM", "GIT_CONFIG_GLOBAL"].map(|name| (name, settings.clone()));
        let workspace = repo.workspace();
        let stage = crate::mutation::mutate_file(
            &workspace,
            &resource,
            sage_domain::file_operations::GitFileMutationAction::Stage,
        );
        let result = block_on(HOST_CONFIG_FILES.scope(person, stage));
        assert_eq!(result.is_err(), refused, "{step}: {result:?}");
        let _ = fs::remove_file(repo.root.join(".git/index"));
    }
}

#[test]
fn a_merge_is_committed_with_few_git_programs() {
    let repository = TestRepository::new();
    let root = &repository.root;
    git(root, &["commit", "-q", "--allow-empty", "-m", "first"]);
    git(root, &["checkout", "-qb", "later"]);
    git(root, &["commit", "-q", "--allow-empty", "-m", "later"]);
    git(root, &["checkout", "-q", "-"]);
    git(root, &["merge", "-q", "--no-ff", "--no-commit", "later"]);
    let workspace = repository.workspace();
    let programs = crate::process::GitCommandCounts::observe(workspace.root());
    block_on(commit_staged(&workspace, "Merge branch 'later'")).unwrap();
    assert!(programs.total() <= 15, "{}", programs.total());
    let parents = git_stdout(root, &["log", "-1", "--format=%P"]);
    assert_eq!(parents.split_whitespace().count(), 2);
    assert!(!root.join(".git/MERGE_HEAD").exists());
    assert!(!root.join(".git/MERGE_MSG").exists());
}

#[test]
fn a_commit_works_after_a_rebase_with_a_conflict_is_finished() {
    let repository = TestRepository::new();
    let root = &repository.root;
    commit_file(root, "a.txt", "base");
    git(root, &["checkout", "-qb", "work"]);
    commit_file(root, "a.txt", "work");
    git(root, &["checkout", "-q", "-"]);
    commit_file(root, "a.txt", "main");
    git(root, &["checkout", "-q", "work"]);
    let rebase = crate::process::fixture_git()
        .args(["rebase", "-q", "@{-1}"])
        .current_dir(root)
        .output();
    assert!(!rebase.unwrap().status.success());
    repository.stage("a.txt", "both");
    let refused = block_on(commit_staged(&repository.workspace(), "too early")).unwrap_err();
    assert!(refused.to_string().contains("rebase"), "{refused}");
    git(root, &["-c", "core.editor=true", "rebase", "--continue"]);
    repository.stage("a.txt", "next");
    block_on(commit_staged(&repository.workspace(), "next")).unwrap();
}
