//! A repository, the repositories nested in it, and folders that Git cannot open
//! each say what is theirs.

use std::{fs, path::Path};

use sage_domain::file_operations::GitFileMutationAction::Discard;
use sage_git::{batch::mutate_paths, status};
use sage_test_support::temp_dir::TestTempDir;

use crate::support::{git, init, open, refusal, resource};

fn committed(root: &Path, file: &str) {
    fs::create_dir_all(root).unwrap();
    init(root);
    fs::write(root.join(file), "first\n").unwrap();
    git(root, &["add", "--", file]);
    git(root, &["commit", "-q", "-m", "seed"]);
}

fn root_status(root: &Path) -> sage_domain::repository::RootRepositoryStatus {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(status(&open(root))).unwrap()
}

fn changes(root: &Path) -> Vec<String> {
    let status = root_status(root);
    assert_eq!(status.state, "repository", "{root:?}: {:?}", status.message);
    let mut changes: Vec<_> = status
        .changes
        .into_iter()
        .map(|change| {
            format!(
                "{} {}",
                change.resource.relative_path, change.worktree_status
            )
        })
        .collect();
    changes.sort();
    changes
}

#[test]
fn parent_and_nested_repositories_both_report_status() {
    let fixture = TestTempDir::new("sage-git-nested");
    let (parent, library) = (fixture.path().join("parent"), fixture.path().join("lib"));
    committed(&parent, "parent.txt");
    committed(&library, "lib.txt");
    let nested = parent.join("nested");
    committed(&nested, "nested.txt");
    let library_url = library.to_str().unwrap();
    let allowed = "protocol.file.allow=always";
    let submodule = ["-c", allowed, "submodule", "add", "-q", library_url, "sub"];
    git(&parent, &submodule);
    git(&parent, &["commit", "-q", "-m", "add submodule"]);
    let embedded = parent.join("embedded");
    committed(&embedded, "embedded.txt");
    git(&parent, &["add", "embedded"]);

    fs::write(parent.join("parent.txt"), "changed\n").unwrap();
    fs::write(parent.join("parent-new.txt"), "new\n").unwrap();
    fs::write(nested.join("nested.txt"), "changed\n").unwrap();
    fs::write(nested.join("nested-new.txt"), "new\n").unwrap();
    fs::write(parent.join("sub/lib.txt"), "dirty\n").unwrap();
    fs::write(embedded.join("embedded.txt"), "moved\n").unwrap();
    git(&embedded, &["commit", "-qam", "move gitlink"]);

    assert_eq!(
        changes(&parent),
        [
            "embedded modified",
            "parent-new.txt untracked",
            "parent.txt modified"
        ]
    );
    assert_eq!(
        changes(&nested),
        ["nested-new.txt untracked", "nested.txt modified"]
    );
    assert_eq!(changes(&parent.join("sub")), ["lib.txt modified"]);

    let discard = |paths: &[&str]| {
        let files: Vec<_> = paths.iter().copied().map(resource).collect();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(mutate_paths(&open(&parent), &files, Discard))
    };
    assert_eq!(discard(&["embedded", "parent.txt"]).unwrap(), 1);
    assert_eq!(
        changes(&parent),
        ["embedded modified", "parent-new.txt untracked"]
    );
    assert!(refusal(discard(&["embedded"])).contains("is a submodule"));
}

#[cfg(unix)]
#[test]
fn a_folder_link_to_another_place_leaves_the_other_changes_listed() {
    use crate::support::Repository;
    use sage_domain::file_operations::GitFileMutationAction::Stage;

    let outside = TestTempDir::new("sage-git-outside-link");
    let repository = Repository::unborn();
    fs::create_dir(repository.path("docs")).unwrap();
    repository.write("docs/guide.txt", "first\n");
    repository.commit("guide");
    fs::rename(repository.path("docs"), outside.join("docs")).unwrap();
    std::os::unix::fs::symlink(outside.join("docs"), repository.path("docs")).unwrap();
    repository.write("new.txt", "new\n");
    assert_eq!(
        changes(repository.root()),
        [
            "docs untracked",
            "docs/guide.txt deleted",
            "new.txt untracked"
        ]
    );
    let all = ["docs/guide.txt", "new.txt"].map(resource);
    let stage = |paths| repository.run(mutate_paths(&repository.workspace, paths, Stage));
    assert_eq!(stage(&all).unwrap(), 1);
    assert_eq!(changes(repository.root())[2], "new.txt unchanged");
    assert!(refusal(stage(&all[..1])).contains("behind a link"));
}

#[test]
fn nested_root_with_an_unusable_git_entry_says_how_to_repair_it() {
    let fixture = TestTempDir::new("sage-git-invalid-nested");
    let parent = fixture.path().join("parent");
    committed(&parent, "parent.txt");
    let plain = parent.join("plain");
    fs::create_dir_all(&plain).unwrap();
    let inside_parent = root_status(&plain).message.unwrap();
    assert!(inside_parent.contains("inside a parent Git repository"));

    let [moved, damaged] = ["moved-submodule", "damaged"].map(|name| parent.join(name));
    fs::create_dir_all(&moved).unwrap();
    fs::write(moved.join(".git"), "gitdir: ../missing/modules/x\n").unwrap();
    fs::create_dir_all(damaged.join(".git")).unwrap();
    for (root, repair) in [(moved, ".git file"), (damaged, ".git directory")] {
        let status = root_status(&root);
        let message = status.message.unwrap_or_default();
        assert_eq!(status.state, "notRepository", "{root:?}");
        assert!(message.contains(repair), "{root:?}: {message}");
    }
}
