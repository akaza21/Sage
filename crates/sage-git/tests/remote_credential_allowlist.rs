use sage_core::error::{AppError, GitCredentialHelperFailure};
use sage_git::remote_transport::{fetch_listed_remote as fetch, push_listed_remote as push};
use sage_git::{public_error::remote_transport as pub_err, pull::pull_fast_forward as pull};
use sage_test_support::factories::{TestFolders, init_fixture_git_repo, run_fixture_git as git};
use std::io::{Read, Write};
use std::time::{Duration, Instant};

#[tokio::test]
async fn remote_credential_allowlist_and_transport_security_contracts() {
    let dir = TestFolders::new("sage-g16");
    let (rem, repo) = (dir.root("r.git"), dir.root("w"));
    git(&rem, &["init", "-q", "--bare", "-b", "main"]);
    init_fixture_git_repo(&repo);
    let g = |a: &[&str]| git(&repo, a);
    std::fs::write(repo.join("a.txt"), "1\n").unwrap();
    g(&["add", "a.txt"]);
    g(&["commit", "-q", "-m", "s"]);
    let orig = rem.to_string_lossy().replace('\\', "/");
    g(&["remote", "add", "origin", &orig]);
    let ws = sage_workspace::Workspace::open("p", "r", &repo).unwrap();
    g(&["config", "credential.useHttpPath", "true"]);
    g(&["config", "credential.username", "alice"]);
    assert_eq!(sage_git::status(&ws).await.unwrap().state, "repository");
    push(&ws, "origin").await.unwrap();
    fetch(&ws, "origin").await.unwrap();
    let bad = |r: Result<(), AppError>, w| matches!(r, Err(AppError::UnsafeRepositoryConfig(m)) if m.contains(w));
    for (k, v, w) in [
        ("credential.helper", "!x", "credential.helper"),
        ("http.sslVerify", "false", "http.sslverify"),
        ("http.https://x.sslCAInfo", "c", "http.*.sslcainfo"),
        ("remote.origin.proxy", "http://x:9", "proxy"),
        ("url.x.insteadOf", "y", "insteadof"),
        ("credential.interactive", "always", "interactive"),
    ] {
        g(&["config", k, v]);
        let st = sage_git::status(&ws).await.map(drop);
        let blk = k == "credential.helper";
        assert!(if blk { bad(st, w) } else { st.is_ok() }, "{k}");
        assert!(bad(fetch(&ws, "origin").await, w) && bad(push(&ws, "origin").await, w));
        g(&["config", "--unset", k]);
    }
    std::fs::write(repo.join("a.txt"), "2\n").unwrap();
    g(&["commit", "-qam", "u"]);
    push(&ws, "origin").await.unwrap();
    g(&["reset", "-q", "--hard", "HEAD~1"]);
    g(&["config", "http.sslVerify", "false"]);
    assert!(bad(pull(&ws).await, "http.sslverify"));
    g(&["config", "--unset", "http.sslVerify"]);
    pull(&ws).await.unwrap();
    assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "2\n");
    std::fs::write(repo.join("a.txt"), "3\n").unwrap();
    g(&["commit", "-qam", "v"]);
    let server_lock = rem.join("refs/heads/main.lock");
    std::fs::write(&server_lock, "").unwrap();
    let refused = push(&ws, "origin").await.unwrap_err();
    assert!(refused.to_string().contains("main.lock"), "{refused}");
    assert!(!pub_err(&refused).contains("main.lock"));
    std::fs::remove_file(server_lock).unwrap();
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let error = "001e# service=git-upload-pack\n00000060ERR https://u:ab)cd@host/x Authorization: Bearer tok1 [host credential helper not admitted]\n";
        let unauthorized = "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"s\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let refused = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/x-git-upload-pack-advertisement\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{error}",
            error.len()
        );
        for mut client in l.incoming().flatten() {
            let _ = client.set_read_timeout(Some(Duration::from_secs(1)));
            let mut request = Vec::new();
            let mut part = [0u8; 1024];
            while !request.ends_with(b"\r\n\r\n") {
                match client.read(&mut part) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => request.extend_from_slice(&part[..read]),
                }
            }
            let asks_for_error = request.starts_with(b"GET /e/");
            let response = if asks_for_error {
                &*refused
            } else {
                unauthorized
            };
            let _ = client.write_all(response.as_bytes());
            let _ = client.shutdown(std::net::Shutdown::Write);
        }
    });
    let u = |p| format!("http://127.0.0.1:{port}/{p}");
    g(&["remote", "add", "a", &u("4")]);
    g(&["remote", "add", "e", &u("e")]);
    let t0 = Instant::now();
    let e4 = push(&ws, "a").await.unwrap_err().to_string();
    let ok4 = e4.contains("terminal prompts disabled")
        || e4.contains("401")
        || e4.contains("Auth")
        || e4.contains("not admitted");
    assert!(t0.elapsed() < Duration::from_secs(5) && ok4, "{e4}");
    let err = fetch(&ws, "e").await.unwrap_err();
    let (raw, pm) = (err.to_string(), pub_err(&err));
    assert!(
        raw.contains("https://<redacted>@host/x") && !raw.contains("ab)cd"),
        "{raw}"
    );
    assert!(!pm.contains("ab)cd") && !pm.contains("tok1") && !pm.contains("not admitted"));
    let failure = AppError::GitCredentialHelper(GitCredentialHelperFailure::DiscoveryFailed);
    assert!(pub_err(&failure).contains("discovery failed"));
}

#[tokio::test]
async fn the_command_log_hides_what_signs_in_to_a_remote() {
    let dir = sage_test_support::temp_dir::TestTempDir::new("sage-git-command-log");
    sage_test_support::factories::init_fixture_git_repo(dir.path());
    let folder = dir.path().file_name().unwrap().to_string_lossy();
    let commands = sage_git::command_log::subscribe();
    for (args, shown) in [
        (
            &["-c", "http.extraHeader=X-Key: hush", "status", "a b"][..],
            r#"> git status "a b" ["#,
        ),
        (
            &["commit-tree", "HEAD^{tree}", "-m", "hush"],
            "> git commit-tree HEAD^{tree} -m <message> [",
        ),
        (
            &["ls-remote", "http://me:hush@127.0.0.1:1/r?access=hush"],
            "> git ls-remote http://<redacted>@127.0.0.1:1/r?<redacted> [",
        ),
        (
            &["config", "--get", "http.extraHeader", "Private-Token: hush"],
            r#"> git config --get http.extraHeader Private-Token:<redacted> ["#,
        ),
    ] {
        for _ in 0..2 {
            let _ = sage_git::run_git(dir.path(), args, 1024).await;
        }
        let commands = commands.borrow();
        let logged = commands.iter().map(ToString::to_string);
        let logged = logged.collect::<Vec<_>>();
        let shown = format!("{folder}{shown}");
        let listed = logged.iter().filter(|line| line.starts_with(&shown));
        assert_eq!(listed.count(), 1, "{logged:#?}");
        assert!(!logged.iter().any(|line| line.contains("hush")));
    }
}
