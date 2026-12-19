//! Black-box contracts for security-scoped HTTPS Git credential-helper allowlisting (G16).
//!
//! Contracts locked in:
//! 1. Repo-local `credential.helper` stays refused everywhere; benign `credential.useHttpPath`
//!    and `credential.username` do not break `status`; transport/auth-steering keys (`http.*`,
//!    `remote.*.proxy`, `url.*.insteadOf`/`pushInsteadOf`, `credential.interactive`) keep
//!    `status` working while failing closed on `fetch`, `push`, and `pull`.
//! 2. Local `run_git` stays isolated from host helpers; bare-remote `push`/`fetch`/`pull`
//!    succeed; HTTP `401` fails fast (`< 5 s`); Smart-HTTP `ERR` packets scrub `u:ab)cd@` and
//!    `Authorization:` headers from `AppError::Git` and `public_error::remote_transport`.

use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use sage_core::error::AppError;
use sage_git::{
    public_error,
    pull::pull_fast_forward,
    remote_transport::{fetch_listed_remote, push_listed_remote},
    run_git, status,
};
use sage_test_support::{
    factories::{init_fixture_git_repo, run_fixture_git as git},
    temp_dir::TestTempDir as TempDir,
};
use sage_workspace::Workspace;

fn seed_repo(base: &Path) -> (Workspace, PathBuf) {
    let (remote, repo) = (base.join("remote.git"), base.join("repo"));
    fs::create_dir_all(&remote).unwrap();
    fs::create_dir_all(&repo).unwrap();
    git(&remote, &["init", "-q", "--bare", "-b", "main"]);
    init_fixture_git_repo(&repo);
    git(&repo, &["checkout", "-q", "-B", "main"]);
    fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "a.txt"]);
    git(&repo, &["commit", "-q", "-m", "seed"]);
    let url = remote.to_string_lossy().replace('\\', "/");
    git(&repo, &["remote", "add", "origin", &url]);
    (
        Workspace::open("proj-g16", "root-g16", &repo).unwrap(),
        remote,
    )
}

fn spawn_http(
    resp: Vec<u8>,
) -> (
    String,
    Arc<AtomicUsize>,
    Arc<AtomicBool>,
    thread::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (hits, stop) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let (h, s) = (Arc::clone(&hits), Arc::clone(&stop));
    let join = thread::spawn(move || {
        while !s.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut conn, _)) => {
                    h.fetch_add(1, Ordering::SeqCst);
                    let _ = conn.set_read_timeout(Some(Duration::from_millis(200)));
                    let _ = conn.read(&mut [0_u8; 2048]);
                    let _ = conn.write_all(&resp);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });
    (
        format!("http://127.0.0.1:{port}/org/private.git"),
        hits,
        stop,
        join,
    )
}

#[test]
fn repo_config_policies_for_local_vs_remote_transport() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let benign = TempDir::new("sage-g16-benign");
    let (bws, _) = seed_repo(benign.path());
    git(bws.root(), &["config", "credential.useHttpPath", "true"]);
    git(bws.root(), &["config", "credential.username", "alice"]);
    assert_eq!(rt.block_on(status(&bws)).unwrap().state, "repository");
    rt.block_on(push_listed_remote(&bws, "origin")).unwrap();
    rt.block_on(fetch_listed_remote(&bws, "origin")).unwrap();

    for (key, val, want, blocks_status) in [
        (
            "credential.helper",
            "!echo pwned",
            "credential.helper",
            true,
        ),
        (
            "credential.https://github.com.helper",
            "manager",
            "credential.*.helper",
            true,
        ),
        ("http.sslVerify", "false", "http.sslverify", false),
        (
            "http.https://github.com/.sslCAInfo",
            "ca.pem",
            "http.*.sslcainfo",
            false,
        ),
        ("http.proxy", "http://127.0.0.1:9", "http.proxy", false),
        (
            "http.curloptResolve",
            "github.com:443:127.0.0.1",
            "http.curloptresolve",
            false,
        ),
        ("http.extraHeader", "X-Test: 1", "http.extraheader", false),
        ("http.cookieFile", "c.txt", "http.cookiefile", false),
        (
            "remote.origin.proxy",
            "http://127.0.0.1:9",
            "remote.origin.proxy",
            false,
        ),
        (
            "url.https://evil.example/.insteadOf",
            "https://github.com/",
            "url.*.insteadof",
            false,
        ),
        (
            "url.https://evil.example/.pushInsteadOf",
            "https://github.com/",
            "url.*.pushinsteadof",
            false,
        ),
        (
            "credential.interactive",
            "always",
            "credential.interactive",
            false,
        ),
    ] {
        let dir = TempDir::new("sage-g16-policy");
        let (ws, _) = seed_repo(dir.path());
        git(ws.root(), &["config", key, val]);
        let st = rt.block_on(status(&ws));
        if blocks_status {
            assert!(
                matches!(st, Err(AppError::UnsafeRepositoryConfig(ref m)) if m.contains(want)),
                "{key}: {st:?}"
            );
        } else {
            assert!(st.is_ok(), "{key} must not block status: {st:?}");
        }
        for res in [
            rt.block_on(fetch_listed_remote(&ws, "origin")),
            rt.block_on(push_listed_remote(&ws, "origin")),
        ] {
            assert!(
                matches!(res, Err(AppError::UnsafeRepositoryConfig(ref m)) if m.contains(want)),
                "{key}: {res:?}"
            );
        }
    }
}

#[test]
fn local_isolation_http_401_fail_fast_smart_http_scrub_and_roundtrip() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dir = TempDir::new("sage-g16-live");
    let (ws, remote) = seed_repo(dir.path());

    let cfg = rt
        .block_on(run_git(
            ws.root(),
            &["config", "--list", "--show-origin"],
            64 * 1024,
        ))
        .unwrap();
    assert!(cfg.succeeded() && !String::from_utf8_lossy(&cfg.stdout).contains("credential.helper"));

    rt.block_on(push_listed_remote(&ws, "origin")).unwrap();
    let peer = dir.path().join("peer");
    git(
        dir.path(),
        &[
            "clone",
            "-q",
            &remote.to_string_lossy().replace('\\', "/"),
            "peer",
        ],
    );
    git(&peer, &["config", "user.email", "sage@example.invalid"]);
    git(&peer, &["config", "user.name", "Sage Test"]);
    fs::write(peer.join("a.txt"), "two\n").unwrap();
    git(&peer, &["commit", "-qam", "remote-update"]);
    git(&peer, &["push", "-q", "origin", "main"]);
    rt.block_on(fetch_listed_remote(&ws, "origin")).unwrap();
    git(ws.root(), &["config", "http.sslVerify", "false"]);
    let pull_err = rt.block_on(pull_fast_forward(&ws));
    assert!(
        matches!(pull_err, Err(AppError::UnsafeRepositoryConfig(ref m)) if m.contains("http.sslverify"))
    );
    git(ws.root(), &["config", "--unset", "http.sslVerify"]);
    rt.block_on(pull_fast_forward(&ws)).unwrap();
    assert_eq!(
        fs::read_to_string(ws.root().join("a.txt")).unwrap(),
        "two\n"
    );

    let r401 = b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"sage\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec();
    let (auth_url, hits, stop401, j401) = spawn_http(r401);
    git(ws.root(), &["remote", "add", "auth", &auth_url]);
    for push in [false, true] {
        let t0 = Instant::now();
        let res = if push {
            rt.block_on(push_listed_remote(&ws, "auth"))
        } else {
            rt.block_on(fetch_listed_remote(&ws, "auth"))
        };
        assert!(
            t0.elapsed() < Duration::from_secs(5),
            "401 hung: {:?}",
            t0.elapsed()
        );
        assert!(matches!(res, Err(AppError::Git(_))), "{res:?}");
    }
    stop401.store(true, Ordering::Relaxed);
    let _ = j401.join();
    assert!(hits.load(Ordering::SeqCst) >= 2);

    let pkt = |s: &str| format!("{:04x}{s}", s.len() + 4);
    let body = format!(
        "{}0000{}",
        pkt("# service=git-upload-pack\n"),
        pkt("ERR https://u:ab)cd@host/x Authorization: Bearer tok1\n")
    );
    let rerr = format!("HTTP/1.1 200 OK\r\nContent-Type: application/x-git-upload-pack-advertisement\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).into_bytes();
    let (err_url, _, stop_err, jerr) = spawn_http(rerr);
    git(ws.root(), &["remote", "add", "errpkt", &err_url]);
    let err = rt.block_on(fetch_listed_remote(&ws, "errpkt")).unwrap_err();
    stop_err.store(true, Ordering::Relaxed);
    let _ = jerr.join();
    let (raw, pub_msg) = (err.to_string(), public_error::remote_transport(&err));
    assert!(
        raw.contains("https://<redacted>@host/x")
            && !raw.contains("ab)cd")
            && !raw.contains("tok1"),
        "{raw}"
    );
    assert!(
        !pub_msg.contains("ab)cd") && !pub_msg.contains("tok1"),
        "{pub_msg}"
    );
    let hint = public_error::remote_transport(&AppError::Git(
        "fatal [host credential helper discovery failed: timeout]".into(),
    ));
    assert!(
        hint.contains("Host credential helper discovery failed"),
        "{hint}"
    );
}
