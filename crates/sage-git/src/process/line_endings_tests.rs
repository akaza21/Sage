use std::{fs, path::Path};

use sage_domain::{file_operations::GitFileMutationAction, resource::ResourceRef};
use sage_test_support::{
    factories::{fixture_git_stdout, init_fixture_git_repo, run_fixture_git as git},
    temp_dir::TestTempDir,
};
use sage_workspace::Workspace;

use crate::{
    blocks::{BlockAction, change_block, file_blocks},
    diff::GitDiffScope,
    mutation::mutate_file,
    process::credential_helpers::HOST_CONFIG_OVERRIDE,
};

/// Undoes the only edit of a Windows file and returns the number of changed
/// lines that were shown, or stages the whole file.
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
    let edited = "one\r\nTWO\r\nthree\r\n";
    fs::write(root.join("a.txt"), edited).unwrap();
    let workspace = Workspace::open("project", "root", root).unwrap();
    let resource = ResourceRef {
        root_id: "root".into(),
        relative_path: "a.txt".into(),
    };
    let host = (system.as_bytes().to_vec(), global.as_bytes().to_vec());
    let run = HOST_CONFIG_OVERRIDE.scope(host, async {
        let shown = file_blocks(&workspace, &resource, GitDiffScope::Unstaged)
            .await
            .unwrap();
        let changed = shown.diff.hunks[0].lines.len();
        if changed == 2 {
            change_block(&workspace, &resource, &shown.version, 0, BlockAction::Undo)
                .await
                .unwrap();
            let undone = fs::read_to_string(root.join("a.txt")).unwrap();
            assert_eq!(undone, "one\r\ntwo\r\nthree\r\n");
            fs::write(root.join("a.txt"), edited).unwrap();
        }
        mutate_file(&workspace, &resource, GitFileMutationAction::Stage)
            .await
            .unwrap();
        changed
    });
    let changed = tokio::runtime::Runtime::new().unwrap().block_on(run);
    (
        changed,
        fixture_git_stdout(root, &["cat-file", "blob", ":a.txt"]),
    )
}

#[test]
fn the_persons_own_line_ending_setting_is_used() {
    let converted = (2, "one\nTWO\nthree\n".to_owned());
    let as_on_disk = (6, "one\r\nTWO\r\nthree\r\n".to_owned());
    let on = "core.autocrlf\ntrue\0";
    let off = "core.autocrlf\nfalse\0";
    for (repository, system, global, expected) in [
        (None, on, "", &converted),
        (None, "core.autocrlf\0", "", &converted),
        (None, off, on, &converted),
        (None, on, off, &as_on_disk),
        (None, "", "", &as_on_disk),
        (Some("false"), on, on, &as_on_disk),
        (Some("true"), off, off, &converted),
    ] {
        let result = edit_windows_file(repository, system, global);
        assert_eq!(&result, expected, "{repository:?} {system:?} {global:?}");
    }
}
