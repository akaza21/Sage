//! Black-box contracts for Source Control status around nested repositories.
//!
//! Contracts locked in:
//! 1. A parent holding nested repositories (an untracked nested checkout, a
//!    dirty submodule, a moved embedded gitlink) reports its own changes, and
//!    each nested repository opened as a root reports only its own changes.
//! 2. A root whose own `.git` Git cannot open says so and how to repair it,
//!    instead of "not a repository" or "inside a parent repository".

use std::{fs, path::Path};

use sage_git::status;
use sage_test_support::{
    factories::{init_fixture_git_repo, run_fixture_git},
    temp_dir::TestTempDir as TempDir,
};
use sage_workspace::Workspace;

fn committed(root: &Path, file: &str) {
    fs::create_dir_all(root).expect("create repository");
    init_fixture_git_repo(root);
    fs::write(root.join(file), "first\n").expect("write tracked file");
    run_fixture_git(root, &["add", "--", file]);
    run_fixture_git(root, &["commit", "-q", "-m", "seed"]);
}

fn root_status(root: &Path) -> sage_domain::repository::RootRepositoryStatus {
    let workspace = Workspace::open("project-nested", "root-nested", root).expect("workspace");
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    runtime.block_on(status(&workspace)).expect("status")
}

fn changes(root: &Path) -> Vec<(String, String)> {
    let status = root_status(root);
    assert_eq!(status.state, "repository", "{root:?}: {:?}", status.message);
    let mut changes: Vec<_> = status
        .changes
        .into_iter()
        .map(|change| (change.resource.relative_path, change.worktree_status))
        .collect();
    changes.sort();
    changes
}

fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    expected
        .iter()
        .map(|(path, state)| ((*path).to_owned(), (*state).to_owned()))
        .collect()
}

#[test]
fn parent_and_nested_repositories_both_report_status() {
    let fixture = TempDir::new("sage-git-nested");
    let (parent, library) = (fixture.path().join("parent"), fixture.path().join("lib"));
    committed(&parent, "parent.txt");
    committed(&library, "lib.txt");
    let nested = parent.join("nested");
    committed(&nested, "nested.txt");
    let library_url = library.to_str().expect("utf-8 path");
    run_fixture_git(
        &parent,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            library_url,
            "sub",
        ],
    );
    run_fixture_git(&parent, &["commit", "-q", "-m", "add submodule"]);
    let embedded = parent.join("embedded");
    committed(&embedded, "embedded.txt");
    run_fixture_git(&parent, &["add", "embedded"]);

    fs::write(parent.join("parent.txt"), "changed\n").expect("modify parent");
    fs::write(parent.join("parent-new.txt"), "new\n").expect("untracked parent");
    fs::write(nested.join("nested.txt"), "changed\n").expect("modify nested");
    fs::write(nested.join("nested-new.txt"), "new\n").expect("untracked nested");
    fs::write(parent.join("sub/lib.txt"), "dirty\n").expect("dirty submodule");
    fs::write(embedded.join("embedded.txt"), "moved\n").expect("embedded change");
    run_fixture_git(&embedded, &["commit", "-qam", "move gitlink"]);

    assert_eq!(
        changes(&parent),
        pairs(&[
            ("embedded", "modified"),
            ("parent-new.txt", "untracked"),
            ("parent.txt", "modified"),
        ])
    );
    assert_eq!(
        changes(&nested),
        pairs(&[("nested-new.txt", "untracked"), ("nested.txt", "modified")])
    );
    assert_eq!(
        changes(&parent.join("sub")),
        pairs(&[("lib.txt", "modified")])
    );
}

#[cfg(unix)]
#[test]
fn a_folder_link_to_another_place_leaves_the_other_changes_listed() {
    use sage_domain::{file_operations::GitFileMutationAction, resource::ResourceRef};
    use sage_git::batch::mutate_paths;

    let fixture = TempDir::new("sage-git-outside-link");
    let (root, outside) = (fixture.path().join("root"), fixture.path().join("outside"));
    fs::create_dir_all(root.join("docs")).expect("create folder");
    committed(&root, "docs/guide.txt");
    fs::create_dir_all(&outside).expect("create other folder");
    fs::rename(root.join("docs"), outside.join("docs")).expect("move folder away");
    std::os::unix::fs::symlink(outside.join("docs"), root.join("docs")).expect("link");
    fs::write(root.join("new.txt"), "new\n").expect("write new file");
    assert_eq!(
        changes(&root),
        pairs(&[
            ("docs", "untracked"),
            ("docs/guide.txt", "deleted"),
            ("new.txt", "untracked"),
        ])
    );
    let workspace = Workspace::open("project-link", "root-link", &root).expect("workspace");
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let resource = |path: &str| ResourceRef {
        root_id: "root-link".into(),
        relative_path: path.into(),
    };
    let all = [resource("docs/guide.txt"), resource("new.txt")];
    let stage = |paths| {
        runtime.block_on(mutate_paths(
            &workspace,
            paths,
            GitFileMutationAction::Stage,
        ))
    };
    assert_eq!(stage(&all).expect("stage the rest"), 1);
    assert_eq!(changes(&root)[2], ("new.txt".into(), "unchanged".into()));
    let refused = stage(&all[..1]).expect_err("only files behind the link");
    assert!(refused.to_string().contains("behind a link"));
}

#[test]
fn nested_root_with_an_unusable_git_entry_says_how_to_repair_it() {
    let fixture = TempDir::new("sage-git-invalid-nested");
    let parent = fixture.path().join("parent");
    committed(&parent, "parent.txt");
    let plain = parent.join("plain");
    fs::create_dir_all(&plain).expect("create subdirectory");
    let inside_parent = root_status(&plain).message.expect("subdirectory message");
    assert!(inside_parent.contains("inside a parent Git repository"));

    for (name, broken_git, repair) in [
        (
            "moved-submodule",
            Some("gitdir: ../missing/modules/x\n"),
            ".git file",
        ),
        ("damaged", None, ".git directory"),
    ] {
        let root = parent.join(name);
        match broken_git {
            Some(pointer) => {
                fs::create_dir_all(&root).expect("create root");
                fs::write(root.join(".git"), pointer).expect("write gitfile");
            }
            None => fs::create_dir_all(root.join(".git")).expect("create empty .git"),
        }
        let status = root_status(&root);
        let message = status.message.unwrap_or_default();
        assert_eq!(status.state, "notRepository", "{name}");
        assert!(message.contains(repair), "{name}: {message}");
    }
}
