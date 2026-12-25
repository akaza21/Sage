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

#[test]
fn commits_and_reverts_as_the_person_git_would_use() {
    use crate::process::credential_helpers::HOST_CONFIG_FILES;
    let global = "[user]\nname = Global Person\nemail = global@example.invalid\n";
    let system = "[user]\nname = System\nemail = system@example.invalid\n";
    let work = format!("{global}[includeIf \"gitdir:**/repo/.git\"]\npath = work\n");
    let author = format!("{global}[author]\nemail = author@example.invalid\n");
    let settings = sage_test_support::temp_dir::TestTempDir::new("sage-git-persons-settings");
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
    let rt = tokio::runtime::Runtime::new().unwrap();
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
        for (n, text) in ["one\n", "two\n", "three\n"].into_iter().enumerate() {
            fs::write(repo.root.join("a.txt"), text).unwrap();
            git(&repo.root, &["add", "."]);
            git(&repo.root, &["commit", "-qm", &n.to_string()]);
        }
        git(&repo.root, &["config", "--unset", "user.name"]);
        git(&repo.root, &["config", "--unset", "user.email"]);
        git(&repo.root, &["config", "extensions.worktreeConfig", "true"]);
        if let Some(setting) = repository {
            git(&repo.root, setting);
        }
        let config = fs::read(repo.root.join(".git/config")).unwrap();

        fs::write(repo.root.join("b.txt"), "new\n").unwrap();
        git(&repo.root, &["add", "."]);
        let person = as_person(system, global);
        rt.block_on(HOST_CONFIG_FILES.scope(person.clone(), commit_staged(&workspace, "b")))
            .unwrap();
        let author = ["log", "-1", "--format=%an %ae"];
        assert_eq!(git_stdout(&repo.root, &author).trim(), expected);

        let conflict = std::process::Command::new("git")
            .args(["-c", "user.name=x", "-c", "user.email=x@example.invalid"])
            .args(["revert", "HEAD~2"])
            .current_dir(&repo.root)
            .output()
            .unwrap();
        assert!(!conflict.status.success());
        fs::write(repo.root.join("a.txt"), "resolved\n").unwrap();
        git(&repo.root, &["add", "."]);
        let revert = crate::revert::continue_revert(&workspace);
        rt.block_on(HOST_CONFIG_FILES.scope(person, revert))
            .unwrap();
        assert_eq!(git_stdout(&repo.root, &author).trim(), expected);
        assert_eq!(fs::read(repo.root.join(".git/config")).unwrap(), config);

        fs::write(repo.root.join("b.txt"), "newer\n").unwrap();
        git(&repo.root, &["add", "."]);
        for (unusable, hint) in [("", "--global user."), ("[user", "git config --list")] {
            let commit = commit_staged(&workspace, "c");
            let refused = rt.block_on(HOST_CONFIG_FILES.scope(as_person("", unusable), commit));
            assert!(
                matches!(&refused, Err(AppError::InvalidRequest(m)) if m.contains(hint)),
                "{refused:?}"
            );
        }
    }
}

#[test]
fn a_filter_of_the_person_stops_staging() {
    use crate::process::credential_helpers::HOST_CONFIG_FILES;
    let repo = TestRepository::new();
    fs::write(repo.root.join(".gitattributes"), "*.key filter=Secret\n").unwrap();
    fs::write(repo.root.join("a.key"), "secret").unwrap();
    let settings = repo.root.with_file_name("settings");
    let resource = sage_domain::resource::ResourceRef {
        root_id: "root-a".into(),
        relative_path: "a.key".into(),
    };
    let rt = tokio::runtime::Runtime::new().unwrap();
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
        let result = rt.block_on(HOST_CONFIG_FILES.scope(person, stage));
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
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(commit_staged(&workspace, "Merge branch 'later'"))
        .unwrap();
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
    let file = root.join("a.txt");
    let commit = |text: &str| {
        fs::write(&file, text).unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", text]);
    };
    commit("base");
    git(root, &["checkout", "-qb", "work"]);
    commit("work");
    git(root, &["checkout", "-q", "-"]);
    commit("main");
    git(root, &["checkout", "-q", "work"]);
    let rebase = crate::process::fixture_git()
        .args(["rebase", "-q", "@{-1}"])
        .current_dir(root)
        .output();
    assert!(!rebase.unwrap().status.success());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let workspace = repository.workspace();
    let commit_now = |message| runtime.block_on(commit_staged(&workspace, message));
    fs::write(&file, "both").unwrap();
    git(root, &["add", "."]);
    let refused = commit_now("too early").unwrap_err().to_string();
    assert!(refused.contains("rebase"), "{refused}");
    git(root, &["-c", "core.editor=true", "rebase", "--continue"]);
    fs::write(&file, "next").unwrap();
    git(root, &["add", "."]);
    commit_now("next").unwrap();
}
