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
    use crate::process::credential_helpers as ch;
    for (s, g, w) in [
        (&b""[..], &b""[..], Ok(vec![])),
        (b"credential.helper\nmanager\0credential.helper\nwincred\0", b"credential.helper\nmanager\0credential.helper\ncache\0", Ok(vec!["manager", "wincred", "cache"])),
        (b"credential.helper\nmanager\0", b"credential.helper\n\0credential.helper\nosxkeychain\0", Ok(vec!["osxkeychain"])),
        (b"credential.helper\nmanager\0", b"credential.https://github.com.helper\n\0credential.https://github.com.helper\n!gh\0", Err("not_admitted")),
        (b"credential.helper\nmanager\0", b"includeIf.gitdir:~/w/.path\nw.cfg\0", Err("not_admitted")),
        (b"credential.helper\n!sh\0credential.helper\n/bin/h\0credential.helper\nstore\0credential.helper\nnetrc\0credential.https://x.helper\nmanager\0", b"", Err("not_admitted")),
    ] { assert_eq!(ch::parse_host_helpers(s, g), w); }
    let inp =
        "fatal: 'https://u:ab)cd@host/x' 'https://u:a'b\"c#d@h/p@1'\nAuthorization: Bearer t1";
    let exp =
        "fatal: 'https://<redacted>@host/x' 'https://<redacted>@h/p@1'\nAuthorization: <redacted>";
    assert_eq!(ch::scrub_credentials(inp), exp);
    let f = Fixture::new();
    let raw = f._base.path().to_string_lossy();
    let base = raw.trim_start_matches(r"\\?\");
    let (lt, rt) = (
        PathBuf::from(format!("{base}/l")),
        PathBuf::from(format!("{base}/r")),
    );
    let mut lp = crate::GitProcessPolicy::read(crate::budget::READ);
    lp.trace2_event = Some(lt.clone());
    let run = crate::cli::run_git_with_policy;
    let st = block_on(run(&f.root, &["status"], 65536, lp)).unwrap();
    assert!(
        st.succeeded()
            && !fs::read_to_string(&lt)
                .unwrap()
                .contains("credential.helper")
    );
    let url = format!("{base}/remote.git").replace('\\', "/");
    git(&f.root, &["remote", "set-url", "origin", &url]);
    let mut rp = crate::GitProcessPolicy::remote_transport(crate::budget::REMOTE);
    rp.trace2_event = Some(rt.clone());
    let h = b"credential.helper\nstore\0credential.helper\ncache\0credential.helper\n!sh\0";
    let ws = f.workspace();
    let fut = crate::remote_transport::fetch_listed_remote_with_policy(&ws, "origin", rp);
    block_on(ch::HOST_CONFIG_OVERRIDE.scope((h.to_vec(), vec![]), fut)).unwrap();
    let log = fs::read_to_string(&rt).unwrap();
    assert!(log.contains(
        "\"-c\",\"core.attributesFile=/dev/null\",\"-c\",\"core.excludesFile=/dev/null\""
    ));
    assert!(log.contains("\"-c\",\"credential.helper=\",\"-c\",\"credential.helper=cache\""));
    assert!(!log.contains("store") && !log.contains("!sh"));
}
