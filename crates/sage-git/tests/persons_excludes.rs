//! Files that the person told Git to ignore everywhere are no changes in Sage either.

use std::process::Command;

use sage_git::status;
use sage_test_support::{factories::init_fixture_git_repo, temp_dir::TestTempDir};
use sage_workspace::Workspace;

const HOME: &str = "SAGE_TEST_PERSONS_HOME";
const TEST: &str = "the_persons_own_ignore_file_applies";

#[test]
fn the_persons_own_ignore_file_applies() {
    let Some(home) = std::env::var_os(HOME) else {
        let home = TestTempDir::new("sage-git-persons-home");
        std::fs::write(home.join("ignored-everywhere"), "*.scratch\n").unwrap();
        let config = "[core]\nexcludesFile = ~/ignored-everywhere\n";
        std::fs::write(home.join(".gitconfig"), config).unwrap();
        let mut again = Command::new(std::env::current_exe().unwrap());
        let again = again.args([TEST, "--exact"]).env(HOME, home.path());
        let again = again
            .env("HOME", home.path())
            .env("USERPROFILE", home.path());
        assert!(again.status().unwrap().success());
        return;
    };
    let root = std::path::Path::new(&home).join("repository");
    std::fs::create_dir(&root).unwrap();
    init_fixture_git_repo(&root);
    for name in ["notes.scratch", "new.txt"] {
        std::fs::write(root.join(name), "text\n").unwrap();
    }
    let workspace = Workspace::open("project", "root", &root).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let changes = runtime.block_on(status(&workspace)).unwrap().changes;
    let names = changes.iter().map(|change| &*change.resource.relative_path);
    assert_eq!(names.collect::<Vec<_>>(), ["new.txt"]);
}
