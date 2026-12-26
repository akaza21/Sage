use std::{fs, path::Path};

use sage_domain::file_operations::GitFileMutationAction;
use sage_test_support::{
    factories::{init_fixture_git_repo, run_fixture_git as git},
    temp_dir::TestTempDir,
};
use sage_workspace::Workspace;

use crate::{
    diff::file_diff, mutation::mutate_file, process::credential_helpers::HOST_CONFIG_FILES,
    workspace::run_git,
};

fn edit_windows_file(
    repository_value: Option<&str>,
    system: &str,
    global: &str,
) -> (usize, String) {
    let dir = TestTempDir::new("sage-git-line-endings");
    let root: &Path = dir.path();
    init_fixture_git_repo(root);
    match repository_value {
        Some(value) => git(root, &["config", "core.autocrlf", value]),
        None => git(root, &["config", "--unset", "core.autocrlf"]),
    }
    fs::write(root.join("a.txt"), "one\r\ntwo\r\nthree\r\n").unwrap();
    git(root, &["-c", "core.autocrlf=true", "add", "."]);
    git(root, &["commit", "-qm", "seed"]);
    fs::write(root.join("a.txt"), "one\r\nTWO\r\nthree\r\n").unwrap();
    let workspace = Workspace::open("project", "root", root).unwrap();
    let resource = workspace.resource("a.txt").unwrap();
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
        let lines = diff.hunks.iter().flat_map(|hunk| &hunk.lines);
        let changed = lines.filter(|line| line.kind != "context").count();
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
        (Some("false"), on, on, &as_on_disk),
        (Some("true"), off, off, &converted),
    ] {
        let result = edit_windows_file(repository, system, global);
        assert_eq!(&result, expected, "{repository:?} {system:?} {global:?}");
    }
}

#[test]
fn global_fsmonitor_true_is_adopted_when_repo_leaves_it_unset_and_daemon_is_running() {
    let dir = TestTempDir::new("sage-git-global-fsmonitor");
    let root = dir.path();
    init_fixture_git_repo(root);
    fs::write(root.join("a.txt"), "seed\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "seed"]);

    #[cfg(windows)]
    struct StopDaemon<'a>(&'a Path);
    #[cfg(windows)]
    impl Drop for StopDaemon<'_> {
        fn drop(&mut self) {
            let _ = std::process::Command::new("git")
                .current_dir(self.0)
                .args(["fsmonitor--daemon", "stop"])
                .output();
        }
    }

    let settings = TestTempDir::new("sage-git-global-fsmonitor-cfg");
    let sys_file = settings.path().join("GIT_CONFIG_SYSTEM");
    let glob_file = settings.path().join("GIT_CONFIG_GLOBAL");
    fs::write(&sys_file, "").unwrap();
    fs::write(&glob_file, "[core]\n\tfsmonitor = true\n").unwrap();
    let host = [
        ("GIT_CONFIG_SYSTEM", sys_file),
        ("GIT_CONFIG_GLOBAL", glob_file),
    ];

    let workspace = Workspace::open("project", "root", root).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let effective_fsmonitor = || {
        rt.block_on(HOST_CONFIG_FILES.scope(host.clone(), async {
            let out = run_git(&workspace, &["config", "--get", "core.fsmonitor"], 256)
                .await
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        }))
    };

    #[cfg(windows)]
    {
        // Without a running daemon, Windows kill-on-close containment forces core.fsmonitor=false.
        assert_eq!(effective_fsmonitor(), "false");

        // Once the daemon is already listening, global core.fsmonitor=true is adopted.
        git(root, &["fsmonitor--daemon", "start"]);
        let _stop = StopDaemon(root);
        // Touch .git/config to invalidate admission cache after starting the daemon.
        let cfg = root.join(".git/config");
        let existing = fs::read_to_string(&cfg).unwrap();
        fs::write(&cfg, format!("{existing}\n")).unwrap();
        assert_eq!(effective_fsmonitor(), "true");

        // Explicit repo-local core.fsmonitor=false still overrides global=true.
        git(root, &["config", "core.fsmonitor", "false"]);
        assert_eq!(effective_fsmonitor(), "false");
    }

    #[cfg(not(windows))]
    assert_eq!(effective_fsmonitor(), "true");
}
