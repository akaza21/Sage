//! Black-box contract tests for `sage-acp-core`.
//!
//! Contracts locked in:
//! 1. `resolve_turn_among` reports loud `AccessDowngrade` instead of silent fallback.
//! 2. `sanitize_command_summary_with_roots` relativizes workspace paths (preserving quotes),
//!    refuses any `..` segment or outside path (`Hidden`), and redacts secrets.
//! 3. `sanitize_diagnostic_text` fails closed when a URL with a query string embeds a token in its path.

use std::path::Path;

use sage_acp_core::{
    AccessDowngradeReason, CommandSummaryError, HarnessTurnAccessRegistry, Mode, Unavailable,
    admitted_modes, collapse_windows_path_backslashes, discover_windows_claude_desktop_bundle,
    hold_back_codex_asking, push_pending_change, redact_token, reply_text, resolve_turn_among,
    rewrite_workspace_command_paths, sanitize_command_summary_with_roots, sanitize_diagnostic_text,
    sanitize_permission_command_with_cwd, sanitize_permission_command_with_roots,
    sanitized_content_output, usable_saved_mode,
};
use sage_acp_protocol::access_mode::SessionAccessMode::{
    AcceptEdits, Ask, Auto, FullAccess, ReadOnly, WorkspaceWrite,
};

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
fn saved_codex_chats_stay_read_only_while_its_asking_modes_are_held_back() {
    let codex = |saved| usable_saved_mode("codex-app-server", saved);
    assert_eq!(codex(Auto), Auto);
    hold_back_codex_asking(true);
    assert_eq!([Ask, AcceptEdits, Auto].map(codex), [ReadOnly; 3]);
    assert_eq!(codex(WorkspaceWrite), WorkspaceWrite);
    assert_eq!(usable_saved_mode("claude-code-sdk", Auto), Auto);
    let offered = admitted_modes("codex-app-server", true, Ok(()));
    assert!(
        offered
            .iter()
            .all(|mode| ![Ask, AcceptEdits, Auto].contains(&mode.id))
    );
    hold_back_codex_asking(false);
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

#[test]
fn wave8_permission_exact_command_backslashes_and_redaction_contracts() {
    // S-39 & S-40: permission approval summary preserves exact workspace path and collapses
    // doubled Windows backslashes while still failing closed on outside paths and secrets.
    let root = Path::new(r"D:\Sage");
    assert_eq!(
        sanitize_permission_command_with_roots(r"git -C D:\\Sage log --oneline -3", &[root])
            .unwrap()
            .as_str(),
        r"git -C D:\Sage log --oneline -3"
    );
    assert_eq!(
        collapse_windows_path_backslashes(r"git -C D:\\Sage\\crates log"),
        r"git -C D:\Sage\crates log"
    );
    assert_eq!(
        sanitize_permission_command_with_roots(r"type C:\Other\secret.txt", &[root]),
        Err(CommandSummaryError::Hidden)
    );
    let with_secret = sanitize_permission_command_with_roots(
        r#"git -C D:\Sage status && curl -H "Authorization: Bearer sk-secret123" https://api.example.com"#,
        &[root],
    )
    .unwrap();
    assert!(with_secret.as_str().contains(r"git -C D:\Sage status"));
    assert!(!with_secret.as_str().contains("sk-secret123"));

    // S-15: normal PowerShell flags (-Path, -PassThru), system shell executables, and prose
    // stay readable while real credentials remain strictly redacted.
    assert_eq!(
        sanitize_permission_command_with_roots(
            r"Get-ChildItem -Path D:\Sage -Depth 2 -PassThru",
            &[root]
        )
        .unwrap()
        .as_str(),
        r"Get-ChildItem -Path D:\Sage -Depth 2 -PassThru"
    );
    assert_eq!(
        redact_token(
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
            false,
            Mode::CommandOutput
        )
        .0,
        "powershell.exe"
    );
    assert_eq!(
        sanitize_command_summary_with_roots(
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe -NoProfile -Command Get-Date",
            &[root]
        )
        .unwrap()
        .as_str(),
        "powershell.exe -NoProfile -Command Get-Date"
    );
    assert_eq!(
        reply_text("Basic architecture overview of Get-ChildItem -Path D:\\Sage"),
        "Basic architecture overview of Get-ChildItem -Path D:\\Sage"
    );
    assert!(!reply_text("Authorization: Bearer sk-live-secret999").contains("sk-live-secret999"));
    assert!(!reply_text("mysql -pMySecret123").contains("MySecret123"));
    assert!(!reply_text("curl -uuser:topsecret https://example.com").contains("topsecret"));
}

#[test]
fn wave8_claude_desktop_bundle_and_harness_turn_access_contracts() {
    // S-03: Windows Claude Desktop MSIX bundle picks highest valid semver dynamically.
    let temp = sage_test_support::temp_dir::TestTempDir::new("sage-claude-msix");
    let base = temp
        .path()
        .join("Claude-Data")
        .join("anthropicpbc.claude_fnn82j28hfe8t")
        .join("claude-code");
    for (ver, hash) in [
        ("2.1.100", "aaaa1111"),
        ("2.1.341", "bbbb2222"),
        ("2.10.0", "cccc3333"),
        ("not-a-semver", "dddd4444"),
    ] {
        let dir = base.join(ver).join(hash);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("claude.exe"), b"stub").unwrap();
    }
    let found = discover_windows_claude_desktop_bundle(temp.path()).expect("claude.exe found");
    assert!(
        found.ends_with(Path::new("2.10.0").join("cccc3333").join("claude.exe")),
        "expected highest semver 2.10.0, got {}",
        found.display()
    );

    // S-07: HarnessTurnAccessRegistry isolates per-chat grants across modes.
    let registry = HarnessTurnAccessRegistry::new();
    registry.record(1, "p1", "c1", "claude-code-sdk", Auto);
    registry.record(1, "p1", "c2", "claude-code-sdk", Ask);
    assert_eq!(registry.lookup(1, "p1", "c1"), Some((Auto, Some("auto"))));
    assert_eq!(registry.lookup(1, "p1", "c2"), Some((Ask, Some("default"))));
    registry.record(1, "p1", "c1", "claude-code-sdk", AcceptEdits);
    assert_eq!(
        registry.lookup(1, "p1", "c1"),
        Some((AcceptEdits, Some("acceptEdits")))
    );
    assert_eq!(registry.lookup(2, "p1", "c1"), None);

    // S-57: lowering FullAccess -> ReadOnly via update_mode updates immediately while preserving binding.
    registry.record(1, "p1", "c3", "claude-code-sdk", FullAccess);
    assert_eq!(
        registry.lookup(1, "p1", "c3"),
        Some((FullAccess, Some("bypassPermissions")))
    );
    registry.update_mode(1, "p1", "c3", None, ReadOnly);
    assert_eq!(registry.lookup(1, "p1", "c3"), Some((ReadOnly, None)));
    registry.update_mode(1, "p1", "c3", None, Ask);
    assert_eq!(registry.lookup(1, "p1", "c3"), Some((Ask, Some("default"))));

    // S-39 partial: cwd shown alongside exact command and safe outside paths stay readable
    // without mangling to `.`, while traversal/secrets/UNC still fail closed.
    let root = Path::new(r"D:\Sage");
    assert_eq!(
        sanitize_permission_command_with_cwd(
            r"cargo test --package sage-db",
            Some(r"D:\Sage\crates\sage-db"),
            &[root],
        )
        .unwrap()
        .as_str(),
        "cargo test --package sage-db\n(cwd: crates/sage-db)"
    );
    assert_eq!(
        sanitize_permission_command_with_cwd(
            r"git -C D:\OtherRepo status",
            Some(r"D:\OtherRepo"),
            &[root],
        )
        .unwrap()
        .as_str(),
        "git -C D:\\OtherRepo status\n(cwd: D:\\OtherRepo)"
    );
    // Traversal / sensitive cwd is omitted rather than leaked; traversal / secret commands fail closed.
    assert_eq!(
        sanitize_permission_command_with_cwd(
            r"git status",
            Some(r"D:\Sage\..\Other\.ssh"),
            &[root],
        )
        .unwrap()
        .as_str(),
        "git status"
    );
    for blocked in [
        r"type D:\Other\..\secret.txt",
        r"type \\server\share\file.txt",
        r"cat D:\Other\.env",
    ] {
        assert_eq!(
            sanitize_permission_command_with_cwd(blocked, None, &[root]),
            Err(CommandSummaryError::Hidden),
            "{blocked}"
        );
    }
    // L-S1 & L-S3: benign Antigravity/Windows commands stay visible (masking only secrets),
    // `-p <crate>`, workspace paths, and `.claude/plans/` are NOT over-redacted, while real
    // secrets remain redacted.
    for (cmd, expected_fragment) in [
        (r"cargo test -p sage-gpui", "cargo test -p sage-gpui"),
        (r"cmd /c dir /b crates", "cmd /c dir /b crates"),
        (
            r"findstr /s /n render_turn apps\sage-gpui\src\*.rs",
            "findstr /s /n render_turn",
        ),
        (
            r#"powershell -NoProfile -Command "Get-ChildItem 'D:\Sage\crates'; Select-String 'render_turn'""#,
            "Select-String 'render_turn'",
        ),
    ] {
        let shown = sanitize_permission_command_with_cwd(cmd, Some(r"D:\Sage"), &[root])
            .unwrap_or_else(|e| panic!("L-S1: benign command hidden ({cmd}): {e:?}"));
        assert!(
            shown.as_str().contains(expected_fragment),
            "L-S1: expected {expected_fragment:?} in {:?}",
            shown.as_str()
        );
    }
    for (raw, expected) in [
        (
            "Run cargo test -p sage-gpui now",
            "Run cargo test -p sage-gpui now",
        ),
        ("mkdir -p foo/bar", "mkdir -p foo/bar"),
    ] {
        assert_eq!(reply_text(raw), expected, "L-S3 must-not-redact prose");
    }
    assert_eq!(
        rewrite_workspace_command_paths(r"Get-Content -LiteralPath D:\Sage\crates\a.rs", &[root])
            .as_ref(),
        "Get-Content -LiteralPath crates/a.rs"
    );
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .expect("BB25: USERPROFILE or HOME must be set for home-path shortening contract");
    let plan_path = format!(
        "File created successfully at: {}\\.claude\\plans\\kind-rolling-sutton.md",
        Path::new(&home).display()
    );
    let plan_out = sanitized_content_output(&plan_path).unwrap();
    assert!(
        plan_out.contains("~/.claude/plans/kind-rolling-sutton.md")
            || plan_out.contains(r"~\.claude\plans\kind-rolling-sutton.md"),
        "P3-6: real home path must shorten cleanly without redacting: {plan_out}"
    );
    // BB12: prose containing `0..10` or `"credentials"` still shortens safe home paths per-token,
    // while sensitive home paths (`~/.ssh/id_rsa`) remain redacted.
    let bb12_prose = format!(
        "Check range 0..10 and credentials docs at {}\\.claude\\plans\\p.md but never {}\\.ssh\\id_rsa",
        Path::new(&home).display(),
        Path::new(&home).display(),
    );
    let bb12_out = sanitized_content_output(&bb12_prose).unwrap();
    assert!(
        (bb12_out.contains("~/.claude/plans/p.md") || bb12_out.contains(r"~\.claude\plans\p.md"))
            && !bb12_out.contains("id_rsa"),
        "BB12: per-path home shortening must keep safe home path and redact .ssh/id_rsa: {bb12_out}"
    );
    // BB10: `-P` is scoped to archive CLIs; `-u` alone does not trigger password context;
    // mixed-case `.Exe` still triggers password-CLI redaction.
    for (prose_cmd, perm_cmd) in [
        ("docker run -P nginx", "docker run -P nginx"),
        ("docker run -p 8080:80 nginx", "docker run -p 8080:80 nginx"),
        (r"grep -P '\d+' file.txt", r"grep -P '\d+' file.txt"),
        (
            "scp -P 2222 file.txt host:/tmp",
            "scp -P 2222 file.txt host:out.txt",
        ),
    ] {
        assert_eq!(
            reply_text(prose_cmd),
            prose_cmd,
            "BB10 must not over-redact prose: {prose_cmd}"
        );
        let perm = sanitize_permission_command_with_roots(perm_cmd, &[root])
            .expect("BB10 safe command must stay displayable");
        assert!(
            !perm.as_str().contains("[redacted]"),
            "BB10 must not over-redact permission command {perm_cmd}: {}",
            perm.as_str()
        );
    }
    let py_cmd = "python -u app.py -p 8080";
    assert!(
        reply_text(py_cmd).contains("-p 8080"),
        "BB10: `-u` alone must not put later `-p 8080` in password context: {}",
        reply_text(py_cmd)
    );
    let py_perm = sanitize_permission_command_with_roots(py_cmd, &[root])
        .expect("BB10 python -u command displayable");
    assert!(
        py_perm.as_str().contains("-p 8080"),
        "BB10: `-u` alone must not redact `-p 8080` in permission command: {}",
        py_perm.as_str()
    );
    // R1 / BB10: scoped `-P` and full-path / mixed-case `.Exe` `-p` password CLIs must redact.
    for (secret_in, leaked) in [
        (
            "Authorization: Bearer sk-live-secret999",
            "sk-live-secret999",
        ),
        ("mysql -pMySecret123", "MySecret123"),
        ("mysql -u x -p MySecret456", "MySecret456"),
        ("MYSQL.Exe -p MixedCaseSecret789 db", "MixedCaseSecret789"),
        ("zip -P hunter2 out.zip", "hunter2"),
        ("unzip -P hunter2 a.zip", "hunter2"),
        ("/usr/bin/sshpass -p hunter2 ssh host", "hunter2"),
        ("/usr/bin/mysql -p hunter2 db", "hunter2"),
        ("cli --password topsecretvalue", "topsecretvalue"),
        ("API_KEY=tok_abcdef123456", "tok_abcdef123456"),
    ] {
        assert!(
            !reply_text(secret_in).contains(leaked),
            "R1 must-redact prose leaked {leaked} in {secret_in}"
        );
    }
    for (perm_cmd, leaked) in [
        ("zip -P hunter2 out.zip", "hunter2"),
        ("mysql -u x -p hunter2 db", "hunter2"),
        ("MYSQL.Exe -p hunter2 db", "hunter2"),
        ("/usr/bin/sshpass -p hunter2 ssh host", "hunter2"),
        ("docker login -u me -p hunter2 ghcr.io", "hunter2"),
        ("podman login -p hunter2 registry.example", "hunter2"),
    ] {
        let shown = sanitize_permission_command_with_roots(perm_cmd, &[root])
            .expect("BB25: command must remain displayable with secret redacted");
        assert!(
            !shown.as_str().contains(leaked) && shown.as_str().contains("[redacted]"),
            "R1/P2-1 must-redact permission leaked {leaked} in {perm_cmd}: {}",
            shown.as_str()
        );
    }
    assert!(
        !reply_text("docker login -u me -p hunter2 ghcr.io").contains("hunter2"),
        "P2-1: docker login -p password must redact in prose too"
    );
    // BB11 + P3-12: Windows relative/drive/trailing-backslash paths stay displayable; real dangling escape fails closed.
    for win_cmd in [r"dir D:\Sage\src\", r"dir .\src\", r"dir src\"] {
        let out = sanitize_permission_command_with_roots(win_cmd, &[root])
            .unwrap_or_else(|e| panic!("P3-12: {win_cmd} must stay displayable: {e:?}"));
        assert!(
            out.as_str().contains("dir"),
            "P3-12 output: {}",
            out.as_str()
        );
    }
    assert_eq!(
        sanitize_permission_command_with_roots(r"echo hello \", &[root]),
        Err(CommandSummaryError::Hidden)
    );
    // P3-16 / P3-3 / P3-18: non-Windows-rooted POSIX backslash escapes in a token with `\ ` unescape
    // to cooked form (`pa\ssword=hunter2\ x` -> `password=hunter2 x`). Without `token_has_posix_escaped_space`,
    // `is_windows_path_backslash` treats `pa\s` as a Windows path separator so `cooked` stays `pa\ssword=...`
    // and leaks `hunter2`; with it, `cooked` becomes `password=hunter2 x` and `redact_tokens` redacts it.
    let obfuscated_secret =
        sanitize_permission_command_with_roots(r"env pa\ssword=hunter2\ x echo ok", &[root])
            .expect("P3-18: command remains displayable with obfuscated assignment redacted");
    assert!(
        !obfuscated_secret.as_str().contains("hunter2")
            && obfuscated_secret.as_str().contains("[redacted]"),
        "P3-18: POSIX backslash unescaping must expose obfuscated password= assignment (fails without token_has_posix_escaped_space): {}",
        obfuscated_secret.as_str()
    );
    let posix_esc = sanitize_permission_command_with_roots(r"rm -rf a\b\ c", &[root])
        .expect("P3-16: benign POSIX escaped-space path stays displayable");
    assert_eq!(posix_esc.as_str(), r"rm -rf a\b\ c");
}

#[cfg(windows)]
#[test]
fn shared_spawn_helpers_start_console_children_without_console_window() {
    use sage_test_support::console_window_fixture::{
        FIXTURE_ARGUMENT, assert_launch_has_no_console_window,
    };
    assert_launch_has_no_console_window(
        "shared_spawn_helpers_start_console_children_without_console_window",
        |executable| {
            let mut cmd = std::process::Command::new(executable);
            cmd.arg(FIXTURE_ARGUMENT)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null());
            let out = sage_process::spawn::spawn_std(&mut cmd)
                .expect("spawn_std hidden console")
                .wait_with_output()
                .expect("wait_with_output");
            assert!(out.status.success());
            out.stdout
        },
    );
}

#[test]
fn a_permission_card_shows_the_whole_command_and_hides_only_its_secrets() {
    let shown = |command: &str| {
        sanitize_permission_command_with_roots(command, &[Path::new("/repo")])
            .unwrap_or_else(|error| panic!("{command}: {error:?}"))
            .as_str()
            .to_owned()
    };
    for command in [
        "git commit -F - <<'EOF'\nDon't lose \"it\"\n\nCo-Authored-By: Claude <noreply@anthropic.com>\nEOF",
        "git commit -m \"$(cat <<'EOF'\nIt's fixed, see git push -u\nEOF\n)\" && git push -u origin my-branch",
        "@'\nIt's fixed\n'@ | git commit -F -",
        "echo don't",
        "cd app\n# don't stop\nnpm ci &&\n  npm test",
        "F=\"$(mktemp -u).json\"; export F",
        "F=$(mktemp -u).json; export F",
        "docker run -u 1000:1000 nginx",
        "python3 -u run.py",
        "git commit -F - <<EOF\nShow who asks\n\nAll tests pass, the key case too.\nEOF",
        "systemctl --user restart sage",
        "bash <<< \"echo two words\"",
        "curl -sSo out.json https://x.dev/a",
        "redis-cli -p 6379 get a",
        "echo done | tee notes.md",
        "echo done | grep password",
        "curl https://x.dev; sort -nu names",
        "redis-cli info; ls -a src",
        "git diff curl -U5",
        "echo done || docker login",
        "echo \"$REGISTRY\" | docker login",
    ] {
        assert_eq!(shown(command), command);
    }
    for (command, kept) in [
        (
            "git commit -F - <<EOF\nDon't use ghp_hunter2hunter2 here\nEOF\necho end",
            "echo end",
        ),
        (
            "cat <<EOF\ntwo password='hunter2\nEOF\necho end",
            "echo end",
        ),
        (
            "nc host 80 <<EOF\nGET / HTTP/1.1\nCookie: a=b; c=hunter2\nHost: x\nEOF",
            "nc host 80",
        ),
        (
            "mysql db <<EOF\nALTER USER 'x' IDENTIFIED BY 'hunter2';\nEOF",
            "mysql db",
        ),
        (
            "cat > .netrc <<EOF\nlogin me password hunter2\nEOF",
            ".netrc",
        ),
        (
            "docker login --password-stdin <<EOF\nhunter2 x\nEOF",
            "docker login",
        ),
        ("docker login --password-stdin <<< hunter2", "docker login"),
        ("sudo -S ls <<< 'my hunter2'", "sudo -S ls"),
        (
            "@'\nhunter2\n'@ | gh auth login --with-token",
            "gh auth login",
        ),
        (
            "cat <<EOF |\nme hunter2\nEOF\ndocker login --password-stdin",
            "docker login",
        ),
        (
            "(cat <<EOF\nme hunter2\nEOF\n) | docker login --password-stdin",
            "docker login",
        ),
        ("cat <<< \"me hunter2\" | chpasswd", "chpasswd"),
        ("sudo --stdin ls <<< 'my hunter2'", "ls"),
        (
            "cat >> ~/.pgpass <<EOF\nh:5432:d:me:hunter2 x\nEOF",
            ".pgpass",
        ),
        ("@\"\nX hunter2\n\"@ | Set-Content .env", "Set-Content"),
        (
            "curl -K - https://x.dev <<EOF\nuser = \"me:hunter2\"\nEOF",
            "https://x.dev",
        ),
        (
            "cat > a <<EOF\nmachine x login me password hunter2\nEOF",
            "cat > a",
        ),
        ("cat > a <<EOF\nmy api key: hunter2\nEOF", "cat > a"),
        ("nc x 6379 <<EOF\nAUTH hunter2\nGET a\nEOF", "nc x"),
        ("nc x 21 <<EOF\nUSER me\nPASS hunter2\nEOF", "nc x"),
        (
            "kubectl apply -f - <<EOF\nkind: Secret\ndata:\n  a: hunter2\nEOF",
            "kubectl",
        ),
        ("psql <<EOF\nALTER ROLE x PASSWORD E'hunter2';\nEOF", "psql"),
        ("http -u hunter2 https://x.dev", "https://x.dev"),
        ("git x;http -u hunter2 y", "git x;http"),
        (
            "docker exec web curl -u \\\n me:hunter2 x",
            "docker exec web",
        ),
        ("curl -u me:hunter2 https://x.dev", "https://x.dev"),
        ("curl -ume:hunter2 https://x.dev", "https://x.dev"),
        ("curl -u  hunter2 https://x.dev", "https://x.dev"),
        (
            "curl -s \\\n  -u \\\n  me:hunter2 https://x.dev",
            "https://x.dev",
        ),
        ("X=\"$(curl -u me:hunter2 https://x.dev)\"", "https://x.dev"),
        ("other -u me:hunter2 run", "run"),
        ("tool --token \\\n  hunter2 run", "run"),
        ("cd a\nmysql -p 'hunter2' db\necho end", "cd a\nmysql"),
        ("curl -su me:hunter2 https://x.dev", "https://x.dev"),
        ("curl -sSume:hunter2 https://x.dev", "https://x.dev"),
        (
            "X=\"$(curl -su me:hunter2 https://x.dev)\"",
            "https://x.dev",
        ),
        ("redis-cli -h x -a hunter2 ping", "ping"),
        (r"mysql -e a\; -p hunter2 db", "mysql"),
        (
            "echo hunter2 | docker login x.dev --password-stdin",
            "docker login",
        ),
        ("echo 'my|hunter2'|sudo -S ls", "sudo -S ls"),
        (
            "bash -c \"echo -n hunter2 | gh auth login --with-token\"",
            "gh auth login",
        ),
        (
            "(printf '%s' hunter2) | docker login --password-stdin",
            "docker login",
        ),
        (
            "'my hunter2' | docker login --password-stdin",
            "docker login",
        ),
    ] {
        let shown = shown(command);
        assert!(!shown.contains("hunter2"), "leaked: {shown}");
        assert!(
            shown.contains("[redacted]") && shown.contains(kept),
            "{shown}"
        );
    }
    for unclear in [
        "echo don't && curl -H 'Cookie: a=b; c=hunter2' x",
        "mysql -p'my hunter2",
        "passwd me <<EOF\nhunter2",
    ] {
        assert_eq!(
            sanitize_permission_command_with_roots(unclear, &[]),
            Err(CommandSummaryError::Hidden),
            "{unclear}"
        );
    }
}

#[test]
fn a_branch_name_after_git_push_is_shown_and_a_login_is_not() {
    for text in [
        "Run `git push -u origin main`, then **stop**.",
        "**`git -C app push --force -u`** and `git add -u` are done.",
    ] {
        assert_eq!(reply_text(text), text);
    }
    let shown = |command| {
        sanitize_command_summary_with_roots(command, &[])
            .unwrap()
            .as_str()
            .to_owned()
    };
    let push = "git stash push -u -m wip && git push -u origin main";
    assert_eq!(shown(push), push);
    for login in [
        "git push && http -u hunter2 x",
        "git push origin; curl -u hunter2 x",
        "mysql -u git -p hunter2 push",
        "git push -u https://me:hunter2@x.dev main",
    ] {
        assert!(!shown(login).contains("hunter2"), "{login}");
        assert!(!reply_text(login).contains("hunter2"), "{login}");
    }
}

#[test]
fn a_comment_or_a_count_of_passed_tests_is_shown_and_a_password_is_not() {
    let shown = |command: &str| {
        sanitize_permission_command_with_roots(command, &[]).map(|text| text.as_str().to_owned())
    };
    for command in [
        "echo \"// one file\" >> src/store.js",
        "Add-Content src/store.js '//TODO: tidy'",
    ] {
        assert_eq!(shown(command).as_deref(), Ok(command));
    }
    for path in [
        "cat //server/share/x",
        "echo '//server/share'",
        "cat //etc/../x",
        r"cat //server\share\x",
        r"cat //etc\..\x",
        "cat //.env",
    ] {
        assert_eq!(shown(path), Err(CommandSummaryError::Hidden), "{path}");
    }
    for text in ["It doesn't pass: 1 of 3 tests passes.", "pass: 12, fail: 0"] {
        assert_eq!(reply_text(text), text);
    }
    for login in [
        "pass: 4821",
        "pass: 1hunter",
        "password: 12",
        "--pass:123",
        "--pass: 123, x",
        "admin:pass:123",
        "admin:pass: 123, x",
        "pass: \"123\"",
    ] {
        assert!(reply_text(login).contains("[redacted]"), "{login}");
    }
}

#[test]
fn a_file_change_is_shown_before_it_happens_without_its_secrets() {
    let shown = |old: &str, new: &str| {
        let mut text = "Edit a.rs?".to_owned();
        push_pending_change(&mut text, "a.rs", old, new);
        text
    };
    let lines = |count: usize| {
        (0..count)
            .map(|n| format!("line {n}\n"))
            .collect::<String>()
    };
    let before = lines(40);
    let after = before
        .replace("line 5\n", "five\n")
        .replace("line 30\n", "");
    assert_eq!(
        shown(&before, &after),
        "Edit a.rs?\n line 2\n line 3\n line 4\n-line 5\n+five\n line 6\n line 7\n line 8\n …\n line 27\n line 28\n line 29\n-line 30\n line 31\n line 32\n line 33"
    );
    let key = |body: &str| {
        format!("-----BEGIN PRIVATE KEY-----\n{body}\nhunter2\n-----END PRIVATE KEY-----\n")
    };
    for (old, new) in [
        ("a\n".to_owned(), "a\nTOKEN=hunter2hunter2\n".to_owned()),
        (key("one"), key("two")),
        (
            "password='hunter2a'\n".to_owned(),
            "password='hunter2b'\n".to_owned(),
        ),
    ] {
        let text = shown(&old, &new);
        assert!(
            !text.contains("hunter2") && text.lines().count() > 1,
            "{text}"
        );
    }
    let mut login = String::new();
    push_pending_change(&mut login, "/home/me/.pgpass", "", "db:5432:x:me:hunter2\n");
    assert!(login.contains("[redacted]") && !login.contains("hunter2"));
    let long = shown("", &lines(20_000));
    assert!(long.len() < 17_000 && long.ends_with("more lines are not shown here"));
    let mut many = "\"".repeat(24_000);
    push_pending_change(&mut many, "a.rs", "", "b\n");
    push_pending_change(&mut many, "a.rs", "", &"\"\n".repeat(300));
    assert!(many.ends_with("this change is too long to show here"));
}

#[test]
fn agents_receive_the_whole_environment_except_sage_and_parent_session_variables() {
    let environment = sage_acp_core::agent_environment(
        [
            ("PATH", "/usr/bin"),
            ("DEMO_TOKEN", "value"),
            ("https_proxy", "http://proxy"),
            ("CLAUDE_CONFIG_DIR", ""),
            ("SAGE_PROFILE_DIR", "/profile"),
            ("CLAUDECODE", "1"),
            ("CLAUDE_CODE_USE_BEDROCK", "1"),
            ("=C:", "C:\\work"),
        ]
        .map(|(name, value)| (name.into(), value.into())),
    );
    let names: Vec<_> = environment.iter().map(|(name, _)| name).collect();
    assert_eq!(
        names,
        [
            "PATH",
            "DEMO_TOKEN",
            "https_proxy",
            "CLAUDE_CODE_USE_BEDROCK"
        ]
    );
    assert!(sage_acp_core::BoundedEnvironment::new(environment).is_ok());
}
