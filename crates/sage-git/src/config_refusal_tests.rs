use std::{fs, path::PathBuf};

use sage_core::error::{AppError, AppResult};

use sage_domain::{file_operations::GitFileMutationAction, resource::ResourceRef};
use sage_workspace::Workspace;

const ROOT_ID: &str = "root-a";

struct Fixture {
    _base: sage_test_support::temp_dir::TestTempDir,
    root: PathBuf,
    sentinel: PathBuf,
    tool: String,
}

impl Fixture {
    fn new() -> Self {
        let base = sage_test_support::temp_dir::TestTempDir::new_canonical("sage-git-refusal");
        let remote = base.join("remote.git");
        let root = base.join("repo");
        fs::create_dir_all(&remote).unwrap();
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        git(&remote, &["init", "-q", "--bare", "-b", "main"]);
        git(&root, &["init", "-q", "-b", "main"]);
        git(&root, &["config", "user.email", "sage@example.invalid"]);
        git(&root, &["config", "user.name", "Sage Test"]);
        fs::write(
            root.join(".gitattributes"),
            "*.txt filter=sentinel diff=sentinel merge=sentinel\n",
        )
        .unwrap();
        fs::write(root.join("a.txt"), "a\n").unwrap();
        git(&root, &["add", "--", ".gitattributes", "a.txt"]);
        git(&root, &["commit", "-q", "-m", "fixture"]);
        git(&root, &["branch", "other"]);
        git(
            &root,
            &[
                "remote",
                "add",
                "origin",
                &remote.to_string_lossy().replace('\\', "/"),
            ],
        );
        fs::write(root.join("a.txt"), "changed\n").unwrap();

        let sentinel = base.join("tool-ran");
        let script = base.join("sentinel-tool");
        sage_test_support::test_executable::write(
            &script,
            format!(
                "#!/bin/sh\necho ran > \"{}\"\nexit 91\n",
                sentinel.to_string_lossy().replace('\\', "/")
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let tool = format!("\"{}\"", script.to_string_lossy().replace('\\', "/"));
        Self {
            _base: base,
            root,
            sentinel,
            tool,
        }
    }

    fn configure(&self, key: &str) {
        git(&self.root, &["config", key, &self.tool]);
    }

    fn workspace(&self) -> Workspace {
        Workspace::open("project-a", ROOT_ID, &self.root).unwrap()
    }

    fn assert_refused(&self, key: &str, result: AppResult<()>) {
        match result {
            Err(AppError::UnsafeRepositoryConfig(message)) => {
                assert!(message.contains(&key.to_ascii_lowercase()), "{message}");
            }
            Err(error) => panic!("{key}: expected a config refusal, got {error}"),
            Ok(()) => panic!("{key}: expected a config refusal, the operation ran"),
        }
        assert!(!self.sentinel.exists(), "{key}: the configured tool ran");
    }
}

use crate::test_fixture::git;

fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Runtime::new().unwrap().block_on(future)
}

#[test]
fn status_reports_the_refusal_as_the_root_message() {
    let fixture = Fixture::new();
    fixture.configure("filter.sentinel.clean");
    let workspace = fixture.workspace();
    fixture.assert_refused(
        "filter.sentinel.clean",
        block_on(crate::status(&workspace)).map(drop),
    );

    let projection = block_on(crate::project_status(vec![(
        ROOT_ID.into(),
        Ok(fixture.workspace()),
    )]));
    let root = &projection.roots[0];
    assert_eq!(root.state, "unavailable");
    assert!(
        root.message
            .as_deref()
            .is_some_and(|message| message.contains("filter.sentinel.clean"))
    );
    assert!(!fixture.sentinel.exists());
}

#[test]
fn stage_refuses_a_clean_filter() {
    let fixture = Fixture::new();
    fixture.configure("filter.sentinel.clean");
    let resource = ResourceRef {
        root_id: ROOT_ID.into(),
        relative_path: "a.txt".into(),
    };
    fixture.assert_refused(
        "filter.sentinel.clean",
        block_on(crate::mutation::mutate_file(
            &fixture.workspace(),
            &resource,
            GitFileMutationAction::Stage,
        )),
    );
}

#[test]
fn checkout_refuses_a_smudge_filter() {
    let fixture = Fixture::new();
    fixture.configure("filter.sentinel.smudge");
    fixture.assert_refused(
        "filter.sentinel.smudge",
        block_on(crate::checkout::checkout_listed_local_branch(
            &fixture.workspace(),
            "other",
        )),
    );
}

#[test]
fn cherry_pick_continue_refuses_a_merge_driver() {
    let fixture = Fixture::new();
    fixture.configure("merge.sentinel.driver");
    fixture.assert_refused(
        "merge.sentinel.driver",
        block_on(crate::conflict::continue_cherry_pick(&fixture.workspace())),
    );
}

#[test]
fn fetch_refuses_an_upload_pack_command() {
    let fixture = Fixture::new();
    fixture.configure("remote.origin.uploadpack");
    fixture.assert_refused(
        "remote.origin.uploadpack",
        block_on(crate::remote_transport::fetch_listed_remote(
            &fixture.workspace(),
            "origin",
        )),
    );
}

#[test]
fn push_refuses_an_ssh_command() {
    let fixture = Fixture::new();
    fixture.configure("core.sshCommand");
    fixture.assert_refused(
        "core.sshCommand",
        block_on(crate::remote_transport::push_listed_remote(
            &fixture.workspace(),
            "origin",
        )),
    );
}

#[test]
fn trace2_scopes_credential_helper_argv_to_remote_transport_only() {
    let fixture = Fixture::new();
    let trace_path = |name: &str| {
        PathBuf::from(
            fixture
                ._base
                .join(name)
                .to_string_lossy()
                .trim_start_matches(r"\\?\"),
        )
    };
    let local_trace = trace_path("local.trace2");
    let remote_trace = trace_path("remote.trace2");
    let mut local_policy = crate::GitProcessPolicy::read(crate::budget::READ);
    local_policy.trace2_event = Some(local_trace.clone());
    let local_out = block_on(crate::cli::run_git_with_policy(
        &fixture.root,
        &["status", "--porcelain=v2"],
        64 * 1024,
        local_policy,
    ))
    .unwrap();
    assert!(local_out.succeeded());
    let local_log = fs::read_to_string(&local_trace).unwrap();
    assert!(
        !local_log.contains("credential.helper"),
        "local argv leaked helper: {local_log}"
    );

    let remote_url = trace_path("remote.git")
        .to_string_lossy()
        .replace('\\', "/");
    git(&fixture.root, &["remote", "set-url", "origin", &remote_url]);
    let mut remote_policy = crate::GitProcessPolicy::remote_transport(crate::budget::REMOTE);
    remote_policy.trace2_event = Some(remote_trace.clone());
    block_on(crate::remote_transport::fetch_listed_remote_with_policy(
        &fixture.workspace(),
        "origin",
        remote_policy,
    ))
    .unwrap();
    let remote_log = fs::read_to_string(&remote_trace).unwrap();
    let helpers = block_on(crate::process::credential_helpers::discover_host_credential_helpers())
        .unwrap_or_default();
    if let Some(first) = helpers.first() {
        assert!(
            remote_log.contains("\"credential.helper=\""),
            "{remote_log}"
        );
        assert!(
            remote_log.contains(&format!("\"credential.helper={first}\"")),
            "{remote_log}"
        );
    } else {
        assert!(!remote_log.contains("credential.helper"), "{remote_log}");
    }
}
