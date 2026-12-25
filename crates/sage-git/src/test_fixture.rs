use std::path::{Path, PathBuf};

use sage_test_support::temp_dir::TestTempDir;

pub use sage_test_support::factories::{
    fixture_git_stdout as git_stdout, init_fixture_git_repo as init, run_fixture_git as git,
};

pub fn commit_file(root: &Path, name: &str, content: &str) {
    std::fs::write(root.join(name), content).expect("write fixture file");
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", name]);
}

pub fn committed_repository(prefix: &str, message: &str) -> PathBuf {
    let root = TestTempDir::unique(prefix).to_path_buf();
    std::fs::create_dir_all(&root).expect("create fixture repository");
    init(&root);
    std::fs::write(root.join("readme.txt"), "first\n").expect("write readme");
    git(&root, &["add", "readme.txt"]);
    git(&root, &["commit", "-q", "-m", message]);
    root
}
