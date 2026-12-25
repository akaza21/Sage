use std::{fs, path::PathBuf};

use sage_core::error::{AppError, AppResult};
use sage_domain::file_operations::GitFileMutationAction;
use sage_test_support::temp_dir::TestTempDir;
use sage_workspace::Workspace;

use crate::{
    checkout::checkout_listed_local_branch,
    conflict::continue_cherry_pick,
    diff::file_diff,
    mutation::mutate_file,
    remote_transport::{fetch_listed_remote, push_listed_remote},
    test_fixture::{commit_file, git, init},
};

struct Fixture {
    base: TestTempDir,
    root: PathBuf,
    sentinel: PathBuf,
    tool: String,
}

impl Fixture {
    fn new() -> Self {
        let base = TestTempDir::new_canonical("sage-git-refusal");
        let (remote, root) = (base.join("remote.git"), base.join("repo"));
        fs::create_dir(&remote).unwrap();
        fs::create_dir(&root).unwrap();
        git(&remote, &["init", "-q", "--bare", "-b", "main"]);
        init(&root);
        let attributes = "*.txt filter=sentinel diff=sentinel merge=sentinel\n";
        fs::write(root.join(".gitattributes"), attributes).unwrap();
        commit_file(&root, "a.txt", "a\n");
        git(&root, &["branch", "other"]);
        git(&root, &["remote", "add", "origin", "../remote.git"]);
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
            base,
            root,
            sentinel,
            tool,
        }
    }

    fn workspace(&self) -> Workspace {
        Workspace::open("project-a", "root-a", &self.root).unwrap()
    }
}

fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Runtime::new().unwrap().block_on(future)
}

#[test]
fn a_tool_that_the_repository_sets_never_runs() {
    type Operation = fn(&Workspace) -> AppResult<()>;
    let operations: [(&str, Operation); 7] = [
        ("filter.sentinel.clean", |workspace| {
            block_on(crate::status(workspace)).map(drop)
        }),
        ("filter.sentinel.clean", |workspace| {
            let file = workspace.resource("a.txt").unwrap();
            let stage = GitFileMutationAction::Stage;
            block_on(mutate_file(workspace, &file, stage))
        }),
        ("diff.sentinel.textconv", |workspace| {
            let file = workspace.resource("a.txt").unwrap();
            block_on(file_diff(workspace, &file)).map(drop)
        }),
        ("filter.sentinel.smudge", |workspace| {
            block_on(checkout_listed_local_branch(workspace, "other"))
        }),
        ("merge.sentinel.driver", |workspace| {
            block_on(continue_cherry_pick(workspace))
        }),
        ("remote.origin.uploadpack", |workspace| {
            block_on(fetch_listed_remote(workspace, "origin"))
        }),
        ("core.sshCommand", |workspace| {
            block_on(push_listed_remote(workspace, "origin"))
        }),
    ];
    for (key, operation) in operations {
        let fixture = Fixture::new();
        git(&fixture.root, &["config", key, &fixture.tool]);
        match operation(&fixture.workspace()) {
            Err(AppError::UnsafeRepositoryConfig(message)) => {
                assert!(message.contains(&key.to_ascii_lowercase()), "{message}");
            }
            other => panic!("{key}: expected a config refusal, got {other:?}"),
        }
        assert!(!fixture.sentinel.exists(), "{key}: the tool ran");
    }

    let fixture = Fixture::new();
    git(&fixture.root, &["config", "diff.external", &fixture.tool]);
    let roots = vec![("root-a".into(), Ok(fixture.workspace()))];
    let projection = block_on(crate::project_status(roots));
    assert_eq!(projection.roots[0].state, "unavailable");
    let message = projection.roots[0].message.as_deref().unwrap();
    assert!(message.contains("diff.external"), "{message}");
}

#[test]
fn trace2_scopes_credential_helper_argv_to_remote_transport_only() {
    use crate::process::credential_helpers as ch;
    use sage_core::error::GitCredentialHelperFailure as F;
    for (s, g, w, failure) in [
        (&b""[..], &b""[..], vec![], None),
        (b"credential.helper\nmanager\0credential.helper\nwincred\0", b"credential.helper\nmanager\0credential.helper\ncache\0", vec!["credential.helper=manager", "credential.helper=wincred", "credential.helper=cache"], None),
        (b"credential.helper\nmanager\0", b"credential.helper\n\0credential.helper\nosxkeychain\0", vec!["credential.helper=osxkeychain"], None),
        (b"credential.helper\nmanager\0", b"credential.https://github.com.helper\n\0credential.https://github.com.helper\n!gh\0", vec!["credential.helper=manager", "credential.https://github.com.helper="], Some(F::NotAdmitted)),
        (b"credential.helper\nmanager\0", b"includeIf.gitdir:~/w/.path\nw.cfg\0", vec![], Some(F::NotAdmitted)),
        (b"credential.helper\n!sh\0credential.helper\n/bin/h\0credential.helper\nstore\0credential.helper\nnetrc\0credential.https://x.helper\nmanager\0", b"", vec![], Some(F::NotAdmitted)),
        (
            b"credential.helper\nmanager-core\0",
            b"credential.https://github.com.helper\n\0credential.https://github.com.helper\n!'/opt/G H/gh' auth git-credential\0credential.https://x.y.helper\n!/opt/G H/gh auth git-credential; id\0credential.http://x.y.helper\n!/opt/G H/gh auth git-credential\0credential.https://x.y.helper\n!/tmp/gh auth git-credential\0",
            vec!["credential.helper=manager-core", "credential.https://github.com.helper=", "credential.https://github.com.helper=!'/opt/G H/gh' auth git-credential"],
            None,
        ),
    ] {
        let same_gh = |path: &std::path::Path| (path == std::path::Path::new("/opt/G H/gh")).then(|| path.to_owned());
        let found = ch::parse_host_helpers(s, g, same_gh);
        assert_eq!((found.settings, found.failure), (w.into_iter().map(String::from).collect(), failure));
    }
    assert!(!ch::is_auth_failure(
        "remote: ERR Authentication failed\nremote: [host credential helper not admitted]"
    ));
    assert!(ch::is_auth_failure(
        "fatal: could not read Username for 'https://x': terminal prompts disabled"
    ));
    let inp =
        "fatal: 'https://u:ab)cd@host/x' 'https://u:a'b\"c#d@h/p@1'\nAuthorization: Bearer t1";
    let exp =
        "fatal: 'https://<redacted>@host/x' 'https://<redacted>@h/p@1'\nAuthorization: <redacted>";
    assert_eq!(ch::scrub_credentials(inp), exp);
    let f = Fixture::new();
    let (local_log, remote_log) = (f.base.join("l"), f.base.join("r"));
    let trace = |log: &PathBuf| Some(sage_core::win32_path::simplified(log));
    let mut policy = crate::GitProcessPolicy::read(crate::budget::READ);
    policy.trace2_event = trace(&local_log);
    let status = crate::cli::run_git_with_policy(&f.root, &["status"], 65536, policy);
    assert!(block_on(status).unwrap().succeeded());
    let log = fs::read_to_string(&local_log).unwrap();
    assert!(!log.contains("credential.helper") && !log.contains("GCM_GUI_PROMPT"));

    let mut policy = crate::GitProcessPolicy::remote_transport(crate::budget::REMOTE);
    policy.trace2_event = trace(&remote_log);
    let helpers = b"credential.helper\nstore\0credential.helper\ncache\0credential.helper\n!sh\0";
    let ws = f.workspace();
    let fetch = crate::remote_transport::fetch_listed_remote_with_policy(&ws, "origin", policy);
    block_on(ch::HOST_CONFIG_OVERRIDE.scope((helpers.to_vec(), vec![]), fetch)).unwrap();
    let log = fs::read_to_string(&remote_log).unwrap();
    for argument in [
        r#""-c","core.attributesFile=/dev/null","-c","core.excludesFile=/dev/null""#,
        r#""-c","credential.helper=","-c","credential.helper=cache""#,
        r#""param":"GCM_INTERACTIVE","value":"never""#,
        r#""param":"GCM_GUI_PROMPT","value":"false""#,
    ] {
        assert!(log.contains(argument), "{argument}");
    }
    assert!(!log.contains("store") && !log.contains("!sh"));

    git(&f.root, &["push", "-q", "-u", "origin", "main"]);
    git(&f.root, &["commit", "--amend", "-qam", "alt"]);
    let not_admitted = (b"credential.helper\n!gh\0".to_vec(), vec![]);
    let push = push_listed_remote(&ws, "origin");
    let error = block_on(ch::HOST_CONFIG_OVERRIDE.scope(not_admitted.clone(), push)).unwrap_err();
    assert!(!crate::public_error::remote_transport(&error).contains("not admitted"));

    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/r", server.local_addr().unwrap());
    let answering = std::thread::spawn(move || {
        let (mut client, _) = server.accept().unwrap();
        let _ = std::io::Read::read(&mut client, &mut [0u8; 1024]);
        let _ = std::io::Write::write_all(&mut client, b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"s\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let _ = client.shutdown(std::net::Shutdown::Write);
    });
    git(&f.root, &["remote", "add", "h401", &url]);
    let fetch = fetch_listed_remote(&ws, "h401");
    let error = block_on(ch::HOST_CONFIG_OVERRIDE.scope(not_admitted, fetch)).unwrap_err();
    answering.join().unwrap();
    assert!(matches!(
        error,
        AppError::GitCredentialHelper(F::NotAdmitted)
    ));
    assert!(crate::public_error::remote_transport(&error).contains("supported: manager"));
}
