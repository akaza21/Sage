use std::{fs, path::Path};

use sage_domain::{file_operations::GitFileMutationAction, resource::ResourceRef};
use sage_test_support::{
    factories::{init_fixture_git_repo, run_fixture_git as git},
    temp_dir::TestTempDir,
};
use sage_workspace::Workspace;

use crate::{
    diff::file_diff, mutation::mutate_file, process::credential_helpers::HOST_CONFIG_FILES,
    workspace::run_git,
};

/// Returns how many lines of a one-line edit read as changed, and what Git
/// stores once the file is staged.
fn edit_windows_file(
    repository_value: Option<&str>,
    system: &str,
    global: &str,
) -> (usize, String) {
    let dir = TestTempDir::new("sage-git-line-endings");
    let root: &Path = dir.path();
    init_fixture_git_repo(root);
    git(root, &["config", "--unset", "core.autocrlf"]);
    if let Some(value) = repository_value {
        git(root, &["config", "core.autocrlf", value]);
    }
    fs::write(root.join("a.txt"), "one\r\ntwo\r\nthree\r\n").unwrap();
    git(root, &["-c", "core.autocrlf=true", "add", "."]);
    git(root, &["commit", "-qm", "seed"]);
    fs::write(root.join("a.txt"), "one\r\nTWO\r\nthree\r\n").unwrap();
    let workspace = Workspace::open("project", "root", root).unwrap();
    let resource = ResourceRef {
        root_id: "root".into(),
        relative_path: "a.txt".into(),
    };
    let settings = TestTempDir::new("sage-git-persons-settings");
    let host =
        [("GIT_CONFIG_SYSTEM", system), ("GIT_CONFIG_GLOBAL", global)].map(|(name, text)| {
            let file = settings.path().join(name);
            fs::write(&file, text).unwrap();
            (name, file)
        });
    fs::write(settings.path().join("included"), "[core]\nautocrlf = true").unwrap();
    let run = HOST_CONFIG_FILES.scope(host, async {
        let diff = file_diff(&workspace, &resource).await.unwrap();
        let changed = diff
            .hunks
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .filter(|line| line.kind != "context")
            .count();
        mutate_file(&workspace, &resource, GitFileMutationAction::Stage)
            .await
            .unwrap();
        let staged = run_git(&workspace, &["cat-file", "blob", ":a.txt"], 1024)
            .await
            .unwrap();
        (changed, String::from_utf8(staged.stdout).unwrap())
    });
    tokio::runtime::Runtime::new().unwrap().block_on(run)
}

#[test]
fn the_persons_own_line_ending_setting_is_used() {
    let converted = (2, "one\nTWO\nthree\n".to_owned());
    let as_on_disk = (6, "one\r\nTWO\r\nthree\r\n".to_owned());
    let on = "[core]\nautocrlf = true";
    let off = "[core]\nautocrlf = false";
    for (repository, system, global, expected) in [
        (None, on, "", &converted),
        (None, "[core]\nautocrlf", "", &converted),
        (None, off, on, &converted),
        (None, off, "[include]\npath = included", &converted),
        (None, on, off, &as_on_disk),
        (None, "", "", &as_on_disk),
        (Some("false"), on, on, &as_on_disk),
        (Some("true"), off, off, &converted),
    ] {
        let result = edit_windows_file(repository, system, global);
        assert_eq!(&result, expected, "{repository:?} {system:?} {global:?}");
    }
}
