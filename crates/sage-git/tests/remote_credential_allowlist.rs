//! Black-box contracts for security-scoped HTTPS Git credential-helper allowlisting (G16).
//!
//! Contracts locked in:
//! 1. Host config parsing admits only the 7 curated OS/cache helpers, honors Git's empty reset,
//!    and rejects `!shell`, arbitrary paths/binaries, `store`/`netrc`, URL-scoped helpers, and
//!    malformed entries.
//! 2. Repo-local `.git/config` `credential.*` keys continue to fail closed with
//!    `AppError::UnsafeRepositoryConfig` across `status`, `fetch_listed_remote`,
//!    `push_listed_remote`, and `pull_fast_forward`.
//! 3. Non-transport commands never see host credential helpers; remote transport works end-to-end
//!    against remotes and never leaks URL credentials or `Authorization` headers in errors.

use std::{fs, path::Path};

use sage_core::error::AppError;
use sage_git::{
    process::credential_helpers::{
        discover_host_credential_helpers, parse_host_credential_helpers, scrub_credentials,
    },
    public_error,
    pull::pull_fast_forward,
    remote_transport::{fetch_listed_remote, push_listed_remote},
    run_git, status,
};
use sage_test_support::{
    factories::{init_fixture_git_repo, run_fixture_git},
    temp_dir::TestTempDir as TempDir,
};
use sage_workspace::Workspace;

fn seed_repo_with_bare_remote(base: &Path) -> Workspace {
    let remote = base.join("remote.git");
    let repo = base.join("repo");
    fs::create_dir_all(&remote).unwrap();
    fs::create_dir_all(&repo).unwrap();
    run_fixture_git(&remote, &["init", "-q", "--bare", "-b", "main"]);
    init_fixture_git_repo(&repo);
    run_fixture_git(&repo, &["checkout", "-q", "-B", "main"]);
    fs::write(repo.join("a.txt"), "one\n").unwrap();
    run_fixture_git(&repo, &["add", "a.txt"]);
    run_fixture_git(&repo, &["commit", "-q", "-m", "seed"]);
    let url = remote.to_string_lossy().replace('\\', "/");
    run_fixture_git(&repo, &["remote", "add", "origin", &url]);
    Workspace::open("proj-g16", "root-g16", &repo).unwrap()
}

#[test]
fn host_credential_helper_allowlist_and_rejection_table() {
    let z = |pairs: &[(&str, Option<&str>)]| -> Vec<u8> {
        let mut buf = Vec::new();
        for (k, v) in pairs {
            buf.extend_from_slice(k.as_bytes());
            if let Some(val) = v {
                buf.push(b'\n');
                buf.extend_from_slice(val.as_bytes());
            }
            buf.push(0);
        }
        buf
    };

    for (label, sys, glob, expected) in [
        (
            "all-allowlisted-deduped",
            z(&[
                ("credential.helper", Some("manager")),
                ("credential.helper", Some("manager-core")),
                ("credential.helper", Some("wincred")),
                ("credential.helper", Some("osxkeychain")),
            ]),
            z(&[
                ("credential.helper", Some("manager")),
                ("credential.helper", Some("libsecret")),
                ("credential.helper", Some("gnome-keyring")),
                ("credential.helper", Some("cache")),
            ]),
            vec![
                "manager",
                "manager-core",
                "wincred",
                "osxkeychain",
                "libsecret",
                "gnome-keyring",
                "cache",
            ],
        ),
        (
            "empty-reset-clears-system-helper",
            z(&[("credential.helper", Some("manager"))]),
            z(&[("credential.helper", Some(""))]),
            vec![],
        ),
        (
            "empty-reset-then-admit-global",
            z(&[("credential.helper", Some("manager"))]),
            z(&[
                ("credential.helper", Some("")),
                ("credential.helper", Some("cache")),
            ]),
            vec!["cache"],
        ),
        (
            "reject-shell-paths-store-netrc-url-scoped-and-malformed",
            z(&[
                ("credential.helper", Some("!sh -c 'echo pwned'")),
                (
                    "credential.helper",
                    Some("!f() { wsl.exe -e bash -c 'gh auth git-credential'; }; f"),
                ),
                ("credential.helper", Some("/usr/local/bin/my-helper")),
                ("credential.helper", Some("C:/evil/helper.exe")),
                ("credential.helper", Some("./relative-helper")),
                ("credential.helper", Some("store")),
                ("credential.helper", Some("netrc")),
                ("credential.helper", Some("cache --timeout=3600")),
                ("credential.helper", Some("https://user:pass@example.com")),
                ("credential.helper", None),
                ("credential.helper", Some("unknown-helper")),
                ("credential.https://github.com.helper", Some("manager")),
                (
                    "credential.https://github.com.helper",
                    Some("!/usr/bin/gh auth git-credential"),
                ),
            ]),
            z(&[]),
            vec![],
        ),
        (
            "asus-system-manager-survives-global-url-shell-helper",
            z(&[("credential.helper", Some("manager"))]),
            z(&[(
                "credential.https://github.com.helper",
                Some("!f() { wsl.exe -e bash -c '~/.local/bin/gh auth git-credential $1'; }; f"),
            )]),
            vec!["manager"],
        ),
    ] {
        assert_eq!(
            parse_host_credential_helpers(&sys, &glob),
            expected,
            "{label}"
        );
    }
}

#[test]
fn repo_local_credential_keys_remain_refused_across_local_and_remote_ops() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    for (key, value, expected_key) in [
        ("credential.helper", "!echo pwned", "credential.helper"),
        (
            "credential.https://github.com.helper",
            "manager",
            "credential.*.helper",
        ),
        ("credential.interactive", "always", "credential.interactive"),
    ] {
        let dir = TempDir::new("sage-g16-refusal");
        let ws = seed_repo_with_bare_remote(dir.path());
        run_fixture_git(ws.root(), &["config", key, value]);
        for (op, res) in [
            ("status", rt.block_on(status(&ws)).map(drop)),
            ("fetch", rt.block_on(fetch_listed_remote(&ws, "origin"))),
            ("push", rt.block_on(push_listed_remote(&ws, "origin"))),
            ("pull", rt.block_on(pull_fast_forward(&ws))),
        ] {
            match res {
                Err(AppError::UnsafeRepositoryConfig(msg)) => {
                    assert!(msg.contains(expected_key), "{key}/{op}: {msg}");
                }
                other => panic!("{key}/{op}: expected UnsafeRepositoryConfig, got {other:?}"),
            }
        }
    }
}

#[test]
fn local_isolation_remote_roundtrip_and_credential_error_scrubbing() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dir = TempDir::new("sage-g16-transport");
    let ws = seed_repo_with_bare_remote(dir.path());

    // Non-transport `run_git` never sees system/global credential helpers.
    let cfg = rt
        .block_on(run_git(
            ws.root(),
            &["config", "--list", "--show-origin"],
            64 * 1024,
        ))
        .unwrap();
    assert!(cfg.succeeded());
    let listing = String::from_utf8_lossy(&cfg.stdout);
    assert!(
        !listing.contains("credential.helper"),
        "local git saw credential.helper: {listing}"
    );

    // Remote transport works cleanly against a local bare remote.
    rt.block_on(push_listed_remote(&ws, "origin")).unwrap();
    rt.block_on(fetch_listed_remote(&ws, "origin")).unwrap();

    // Embedded credentials in a failing HTTPS remote URL never leak in AppError or public_error.
    let secret = "ghp_super_secret_token_987654";
    let secret_url = format!("https://alice:{secret}@127.0.0.1:1/org/private.git");
    run_fixture_git(ws.root(), &["remote", "add", "secret", &secret_url]);
    for res in [
        rt.block_on(fetch_listed_remote(&ws, "secret")),
        rt.block_on(push_listed_remote(&ws, "secret")),
    ] {
        let err = res.expect_err("unreachable HTTPS remote must fail");
        let raw = err.to_string();
        let pub_msg = public_error::remote_transport(&err);
        assert!(
            !raw.contains(secret) && !raw.contains("alice:"),
            "raw leaked: {raw}"
        );
        assert!(
            !pub_msg.contains(secret) && !pub_msg.contains("alice:"),
            "public leaked: {pub_msg}"
        );
    }

    assert_eq!(
        scrub_credentials(
            "fatal: 'https://u:p@ss@host.example/a/b@v1'\nAuthorization: Bearer tok_123\nok"
        ),
        "fatal: 'https://<redacted>@host.example/a/b@v1'\nAuthorization: <redacted>\nok"
    );

    // Live out-of-repo host config probe returns only curated allowlisted helpers.
    let discovered = rt.block_on(discover_host_credential_helpers());
    for helper in &discovered {
        assert!(
            [
                "manager",
                "manager-core",
                "wincred",
                "osxkeychain",
                "libsecret",
                "gnome-keyring",
                "cache",
            ]
            .contains(helper),
            "unexpected host helper admitted: {helper}"
        );
    }
}
