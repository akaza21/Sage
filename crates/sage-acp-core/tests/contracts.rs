//! Black-box contract tests for `sage-acp-core`.
//!
//! Contracts locked in:
//! 1. `resolve_turn_among` reports loud `AccessDowngrade` instead of silent fallback.
//! 2. `sanitize_command_summary_with_roots` relativizes workspace paths (preserving quotes),
//!    refuses any `..` segment or outside path (`Hidden`), and redacts secrets.
//! 3. `sanitize_diagnostic_text` fails closed when a URL with a query string embeds a token in its path.

use std::path::Path;

use sage_acp_core::{
    AccessDowngradeReason, CommandSummaryError, Unavailable, admitted_modes, resolve_turn_among,
    sanitize_command_summary_with_roots, sanitize_diagnostic_text,
};
use sage_acp_protocol::access_mode::SessionAccessMode::{FullAccess, ReadOnly, WorkspaceWrite};

#[test]
fn resolve_turn_among_reports_loud_downgrades() {
    let ro = admitted_modes("pi-rpc", false, Err(Unavailable::Missing));
    let downgraded = resolve_turn_among(&ro, Some(WorkspaceWrite), Some(ReadOnly)).unwrap();
    assert_eq!(downgraded.applied, ReadOnly);
    assert_eq!(
        downgraded.downgrade.map(|d| d.reason),
        Some(AccessDowngradeReason::NotAdmittedByHarness)
    );

    let full = admitted_modes("pi-rpc", true, Ok(()));
    let ok = resolve_turn_among(&full, Some(WorkspaceWrite), Some(ReadOnly)).unwrap();
    assert_eq!((ok.applied, ok.downgrade), (WorkspaceWrite, None));

    let fallback = resolve_turn_among(&ro, None, Some(FullAccess)).unwrap();
    assert_eq!(
        fallback.downgrade.map(|d| d.reason),
        Some(AccessDowngradeReason::FallbackToDefault)
    );
}

#[test]
fn command_summary_and_diagnostic_url_security_contracts() {
    let root = Path::new(r"\\?\C:\SageWork\Repo");
    let run = |cmd| sanitize_command_summary_with_roots(cmd, &[root]);

    assert_eq!(
        run(r"cd C:\SageWork\Repo && git status C:\SageWork\Repo\crates\a.rs")
            .unwrap()
            .as_str(),
        "cd . && git status crates/a.rs"
    );
    assert_eq!(
        run(r"cargo test --manifest-path=C:\SageWork\Repo\Cargo.toml")
            .unwrap()
            .as_str(),
        "cargo test --manifest-path=Cargo.toml"
    );
    // Original quotes stay intact so metacharacters like `;` never look unquoted.
    assert_eq!(
        run(r"cat 'C:\SageWork\Repo\a;b'").unwrap().as_str(),
        "cat 'a;b'"
    );
    for blocked in [
        r"cat C:\SageWork\Repo\link\..\secret",
        r"cat C:\SageWork\Repo\..\..\OtherUser\.ssh\id_rsa",
        "rm -rf /tmp/build",
        r"type D:\work\notes.txt",
    ] {
        assert_eq!(run(blocked), Err(CommandSummaryError::Hidden), "{blocked}");
    }
    let mixed = run(
        r#"cd C:\SageWork\Repo && curl -H "Authorization: Bearer sk-secret123" https://api.example.com?token=abc"#,
    )
    .unwrap();
    assert!(
        mixed.as_str().starts_with("cd . && curl ")
            && !mixed.as_str().contains("sk-secret123")
            && !mixed.as_str().contains("SageWork")
    );

    // POSIX root: partial quotes, shell separators, and backslash escapes must stay Hidden;
    // single matched quote pairs keep their exact quotes and never split on `\` under POSIX.
    let posix_root = Path::new("/repo");
    let run_posix = |cmd| sanitize_command_summary_with_roots(cmd, &[posix_root]);
    assert_eq!(run_posix("cat '/repo/a;b'").unwrap().as_str(), "cat 'a;b'");
    assert_eq!(
        run_posix(r#"cat "/repo/hello world.txt""#)
            .unwrap()
            .as_str(),
        r#"cat "hello world.txt""#
    );
    assert_eq!(
        run_posix(r"cat '/repo/a\b'").unwrap().as_str(),
        r"cat 'a\b'"
    );
    // Relative paths starting with `-` or `~` must be prefixed with `./` so they
    // never read as CLI flags (e.g. `--dry-run`) or home directory (`~`).
    assert_eq!(
        run_posix("npm publish /repo/--dry-run").unwrap().as_str(),
        "npm publish ./--dry-run"
    );
    assert_eq!(run_posix("rm -rf /repo/~").unwrap().as_str(), "rm -rf ./~");
    assert_eq!(
        run(r"cat C:\SageWork\Repo\-rf").unwrap().as_str(),
        "cat ./-rf"
    );
    for spoof in [
        "cat /repo/'x y';rm -rf src",
        r#"cat /repo/"x y"&&rm -rf src"#,
        r"cat /repo/x\ y;rm -rf src",
        r"cat /repo/a\;b",
        "cat /repo/link/../secret",
    ] {
        assert_eq!(
            run_posix(spoof),
            Err(CommandSummaryError::Hidden),
            "{spoof}"
        );
    }

    // URL path tokens (ghp_, JWT, Slack/Discord/Telegram webhooks) fail closed even with `?query`,
    // while benign URLs keep host+path and redact only query values.
    assert_eq!(
        sanitize_diagnostic_text(
            "See https://docs.x.ai/guide?api_key=sk-secret123&redirect=/home/alice/x"
        ),
        "See https://docs.x.ai/guide?api_key=[redacted]&redirect=[redacted]"
    );
    for (url_case, secret) in [
        (
            "fetch https://host/r/ghp_AAAAAAAAAAAAAAAAAAAA?page=1 failed",
            "ghp_AAAA",
        ),
        (
            "fetch https://host/eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.sig?ok=1 failed",
            "eyJhbGciOiJIUzI1NiJ9",
        ),
        (
            "POST https://hooks.slack.com/services/T01234567/B89ABCDEF/superSecretToken987654 failed",
            "superSecretToken987654",
        ),
        (
            "POST https://discord.com/api/webhooks/123456789012345678/AbCdEfGhIjKlMnOpQrStUvWxYz failed",
            "AbCdEfGhIjKlMnOpQrStUvWxYz",
        ),
        (
            "GET https://api.telegram.org/bot12345678:AAH_secret_bot_token_12345/getMe failed",
            "AAH_secret_bot_token_12345",
        ),
    ] {
        let out = sanitize_diagnostic_text(url_case);
        assert!(!out.contains(secret), "leaked secret in: {out}");
        assert!(out.contains("[redacted]"), "missing marker in: {out}");
    }
}
