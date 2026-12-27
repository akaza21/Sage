//! Black-box contract tests for `sage-acp-core`.

use std::path::Path;

use sage_acp_core::{
    AccessDowngradeReason, CommandSummaryError, HarnessTurnAccessRegistry, Unavailable,
    admitted_modes, discover_windows_claude_desktop_bundle, hold_back_codex_asking,
    push_pending_change, reply_text, resolve_turn_among, sanitize_command_summary_with_roots,
    sanitize_diagnostic_text, sanitize_permission_command_with_cwd,
    sanitize_permission_command_with_roots, sanitized_content_output, usable_saved_mode,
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
fn a_command_summary_shows_workspace_paths_relative_and_never_an_outside_path_or_secret() {
    let windows = [Path::new(r"\\?\C:\SageWork\Repo")];
    let posix = [Path::new("/repo")];
    for (roots, command, expected) in [
        (
            &windows,
            r"cd C:\SageWork\Repo && git status C:\SageWork\Repo\crates\a.rs",
            "cd . && git status crates/a.rs",
        ),
        (
            &windows,
            r"cargo test --manifest-path=C:\SageWork\Repo\Cargo.toml",
            "cargo test --manifest-path=Cargo.toml",
        ),
        (&windows, r"cat 'C:\SageWork\Repo\a;b'", "cat 'a;b'"),
        (&windows, r"cat C:\SageWork\Repo\-rf", "cat ./-rf"),
        (
            &windows,
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe -Command Get-Date",
            "powershell.exe -Command Get-Date",
        ),
        (
            &posix,
            r#"cat "/repo/hello world.txt""#,
            r#"cat "hello world.txt""#,
        ),
        (&posix, r"cat '/repo/a\b'", r"cat 'a\b'"),
        (
            &posix,
            "npm publish /repo/--dry-run",
            "npm publish ./--dry-run",
        ),
        (&posix, "rm -rf /repo/~", "rm -rf ./~"),
    ] {
        let shown = sanitize_command_summary_with_roots(command, roots);
        assert_eq!(shown.unwrap().as_str(), expected);
    }
    for (roots, blocked) in [
        (&windows, r"cat C:\SageWork\Repo\link\..\secret"),
        (
            &windows,
            r"cat C:\SageWork\Repo\..\..\OtherUser\.ssh\id_rsa",
        ),
        (&windows, "rm -rf /tmp/build"),
        (&windows, r"type D:\work\notes.txt"),
        (&posix, "cat /repo/'x y';rm -rf src"),
        (&posix, r#"cat /repo/"x y"&&rm -rf src"#),
        (&posix, r"cat /repo/x\ y;rm -rf src"),
        (&posix, r"cat /repo/a\;b"),
        (&posix, "cat /repo/link/../secret"),
    ] {
        assert_eq!(
            sanitize_command_summary_with_roots(blocked, roots),
            Err(CommandSummaryError::Hidden),
            "{blocked}"
        );
    }
}

#[test]
fn tokens_inside_a_url_are_hidden_from_diagnostics() {
    assert_eq!(
        sanitize_diagnostic_text(
            "See https://docs.x.ai/guide?api_key=sk-secret123&redirect=/home/alice/x"
        ),
        "See https://docs.x.ai/guide?api_key=[redacted]&redirect=[redacted]"
    );
    for (url, secret) in [
        ("https://host/r/ghp_AAAAAAAAAAAAAAAAAAAA?page=1", "ghp_AAAA"),
        (
            "https://host/eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.sig?ok=1",
            "eyJhbGciOiJIUzI1NiJ9",
        ),
        (
            "https://hooks.slack.com/services/T01234567/B89ABCDEF/superSecretToken987654",
            "superSecretToken987654",
        ),
        (
            "https://discord.com/api/webhooks/123456789012345678/AbCdEfGhIjKlMnOpQrStUvWxYz",
            "AbCdEfGhIjKlMnOpQrStUvWxYz",
        ),
        (
            "https://api.telegram.org/bot12345678:AAH_secret_bot_token_12345/getMe",
            "AAH_secret_bot_token_12345",
        ),
    ] {
        let shown = sanitize_diagnostic_text(&format!("GET {url} failed"));
        assert!(!shown.contains(secret), "{shown}");
        assert!(shown.contains("[redacted]"), "{shown}");
    }
}

#[test]
fn a_permission_shows_the_exact_command_and_folder_but_never_a_protected_path() {
    let roots = [Path::new(r"D:\Sage")];
    for (command, cwd, expected) in [
        (
            r"git -C D:\\Sage log --oneline -3",
            None,
            r"git -C D:\Sage log --oneline -3",
        ),
        (
            r"Get-ChildItem -Path D:\Sage -Depth 2 -PassThru",
            None,
            r"Get-ChildItem -Path D:\Sage -Depth 2 -PassThru",
        ),
        (
            "cargo test -p sage-db",
            Some(r"D:\Sage\crates\sage-db"),
            "cargo test -p sage-db\n(cwd: crates/sage-db)",
        ),
        (
            r"git -C D:\OtherRepo status",
            Some(r"D:\OtherRepo"),
            "git -C D:\\OtherRepo status\n(cwd: D:\\OtherRepo)",
        ),
        ("git status", Some(r"D:\Sage\..\Other\.ssh"), "git status"),
        (r"cmd /c dir /b crates", None, r"cmd /c dir /b crates"),
        (r"dir .\src\", None, r"dir .\src\"),
        (
            "docker run -p 8080:80 nginx",
            None,
            "docker run -p 8080:80 nginx",
        ),
        (r"rm -rf a\b\ c", None, r"rm -rf a\b\ c"),
    ] {
        let shown = sanitize_permission_command_with_cwd(command, cwd, &roots);
        assert_eq!(shown.unwrap().as_str(), expected);
    }
    for blocked in [
        r"type D:\Other\..\secret.txt",
        r"type \\server\share\file.txt",
        r"cat D:\Other\.env",
        r"echo hello \",
    ] {
        assert_eq!(
            sanitize_permission_command_with_cwd(blocked, None, &roots),
            Err(CommandSummaryError::Hidden),
            "{blocked}"
        );
    }
    assert_eq!(
        sanitize_permission_command_with_roots(r"type C:\Other\secret.txt", &roots),
        Err(CommandSummaryError::Hidden)
    );
}

#[test]
fn passwords_on_a_command_line_are_hidden_and_similar_flags_are_not() {
    let roots = [Path::new(r"D:\Sage")];
    for command in [
        "zip -P hunter2 out.zip",
        "mysql -phunter2",
        "mysql -u x -p hunter2 db",
        "MYSQL.Exe -p hunter2 db",
        "/usr/bin/sshpass -p hunter2 ssh host",
        "docker login -u me -p hunter2 ghcr.io",
        "curl -uuser:hunter2 https://example.com",
        r#"curl -H "Authorization: Bearer hunter2" https://example.com"#,
        "API_KEY=hunter2 run",
    ] {
        let permission = sanitize_permission_command_with_roots(command, &roots).unwrap();
        for shown in [reply_text(command), permission.as_str().to_owned()] {
            assert!(!shown.contains("hunter2"), "{shown}");
            assert!(shown.contains("[redacted]"), "{shown}");
        }
    }
    let escaped = r"env pa\ssword=hunter2\ x echo ok";
    let shown = sanitize_permission_command_with_roots(escaped, &roots).unwrap();
    assert!(!shown.as_str().contains("hunter2"), "{}", shown.as_str());
    for command in [
        "docker run -P nginx",
        r"grep -P '\d+' file.txt",
        "scp -P 2222 file.txt host:out.txt",
        "cargo test -p sage-gpui",
        "mkdir -p foo/bar",
    ] {
        let permission = sanitize_permission_command_with_roots(command, &roots).unwrap();
        assert_eq!(permission.as_str(), command);
        assert_eq!(reply_text(command), command);
    }
    let python = "python -u app.py -p 8080";
    let permission = sanitize_permission_command_with_roots(python, &roots).unwrap();
    for shown in [reply_text(python), permission.as_str().to_owned()] {
        assert!(shown.contains("-p 8080"), "{shown}");
    }
}

#[test]
fn a_path_under_the_home_folder_is_shortened_unless_it_holds_keys() {
    let home = std::env::home_dir().unwrap();
    let plan = home.join(".claude").join("plans").join("p.md");
    let key = home.join(".ssh").join("id_rsa");
    let text = format!(
        "Check range 0..10 and credentials docs at {} but never {}",
        plan.display(),
        key.display()
    );
    let shown = sanitized_content_output(&text).unwrap();
    let short = plan.strip_prefix(&home).unwrap().display().to_string();
    let separator = std::path::MAIN_SEPARATOR;
    assert!(shown.contains(&format!("~{separator}{short}")), "{shown}");
    assert!(!shown.contains("id_rsa"), "{shown}");
}

#[test]
fn the_newest_claude_desktop_bundle_is_found() {
    let temp = sage_test_support::temp_dir::TestTempDir::new("sage-claude-msix");
    let base = temp
        .path()
        .join("Claude-Data/anthropicpbc.claude_fnn82j28hfe8t/claude-code");
    for version in ["2.1.341", "2.10.0", "not-a-semver"] {
        let folder = base.join(version).join("aaaa1111");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("claude.exe"), b"stub").unwrap();
    }
    let roaming = temp.path().join("Roaming");
    let newest = || discover_windows_claude_desktop_bundle(temp.path(), &roaming).unwrap();
    assert!(newest().ends_with("2.10.0/aaaa1111/claude.exe"));
    let store_app = "Packages/Claude_pzs8sxrjxfjjc/LocalCache/Roaming/Claude";
    for (data, version) in [
        (roaming.join("Claude"), "2.11.0"),
        (temp.path().join(store_app), "2.12.0"),
    ] {
        let folder = data.join("claude-code").join(version);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("claude.exe"), b"stub").unwrap();
        assert_eq!(newest(), folder.join("claude.exe"));
    }
}

#[test]
fn a_harness_turn_grant_belongs_to_one_chat_and_follows_a_mode_change_at_once() {
    let registry = HarnessTurnAccessRegistry::new();
    registry.record(1, "p1", "c1", "claude-code-sdk", FullAccess);
    registry.record(1, "p1", "c2", "claude-code-sdk", AcceptEdits);
    assert_eq!(
        registry.lookup(1, "p1", "c1"),
        Some((FullAccess, Some("bypassPermissions")))
    );
    registry.update_mode(1, "p1", "c1", None, ReadOnly);
    assert_eq!(registry.lookup(1, "p1", "c1"), Some((ReadOnly, None)));
    registry.update_mode(1, "p1", "c1", None, Ask);
    assert_eq!(registry.lookup(1, "p1", "c1"), Some((Ask, Some("default"))));
    assert_eq!(
        registry.lookup(1, "p1", "c2"),
        Some((AcceptEdits, Some("acceptEdits")))
    );
    assert_eq!(registry.lookup(2, "p1", "c1"), None);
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
    assert!(shown("a\n", "a\0b\n").ends_with("contains zero characters, which are not shown"));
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

#[test]
fn an_answer_shows_code_and_sentences_about_keys_and_users_as_written() {
    for text in [
        "Use `-u` sets the upstream. The -u flag is short.",
        "python -u app.py",
        "sort -u names.txt",
        "git status -uno",
        "systemctl --user restart sync",
        "docker run -u 1000:1000 image",
        "docker run -u $(id -u):$(id -g) image",
        "docker run --user=\"1000:1000\" image",
        "sudo -u postgres psql",
        "sudo --user=postgres psql",
        "Pass --user to pip install.",
        "The --username option takes your login name.",
        "Run `curl -s x.dev`, then `sort -u names.txt`.",
        "let key = map.get(name);",
        "const key = makeKey(row);",
        "const session = await openSession(id);",
        "def f(key: str, token: Token): ...",
        r#"{"key": "name", "value": 1}"#,
        r#"{"key":"name","id":"a1b2c3d4e5"}"#,
        "const auth = {\n  user: loadUser(id),\n  retries: 3,\n};",
        "const MAX_PASSWORD_LENGTH = 128;",
        "The --key option takes a path.",
        "ssh-add --key ~/.ssh/id_ed25519",
        "--token-limit 4000",
        "Token: a small piece of text.",
        "Bearer tokens are sent in a header.",
        "Authorization: the header that carries the login.",
        "password = getPassword(user)",
        "password = form.password!;",
        "password: String,",
        "type Key = HTMLDivElement; key: HTMLDivElement",
        r#"{"key": "ctrl+shift+p"}"#,
        r#"{"key": "me@example.com"}"#,
        "token: internationalization",
    ] {
        assert_eq!(reply_text(text), text);
        let fenced = format!("```\n{text}\n```");
        assert_eq!(reply_text(&fenced), fenced);
    }
}

#[test]
fn an_answer_hides_values_that_look_like_secrets() {
    for text in [
        "tool -u me:hunter2 run",
        "tool -ume:hunter2 run",
        "tool -u \"me:hunter2 x\" run",
        "tool --user me:hunter2 run",
        "tool --user=me:hunter2 run",
        "tool --user='me:hunter2 x' run",
        "`tool --username me:hunter2`",
        "curl -u hunter2 https://x.dev",
        "curl -uhunter2 https://x.dev",
        "curl --user=hunter2 https://x.dev",
        "curl -u \"hunter2 x\" https://x.dev",
        "http --user hunter2 https://x.dev",
        "let token = \"hunter2\";",
        "session=42a6de0a-hunter2-4fea",
        r#"{"auth": {"password": "my hunter2"}}"#,
        "--password hunter2",
        "--session 'hunter2'",
        "Authorization: ApiKey hunter2",
        "Authorization: Digest username=\"me\", response=\"hunter2\"",
        "Token: hunter2",
        "Bearer hunter2",
        "mysql -p 'hunter2 x' db",
    ] {
        let shown = reply_text(text);
        assert!(!shown.contains("hunter2"), "{text}: {shown}");
        assert!(shown.contains("[redacted]"), "{text}: {shown}");
    }
    for text in [
        "password: 4821",
        "Authorization: Basic dXNlcjpwYXNz",
        "aws_secret_access_key = wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        "password: Tr$Xq!mPz&v",
        "password = \"Summer!Rain$Fall\"",
        "SECRET_KEY='django-insecure-$k#w)z!q@pl_mnbvcx'",
        "API_KEY=abcdefghijklmnopqrstuvwx",
        "api_key: qwkzjxvbnmplhgfd",
        "AUTH_TOKEN=deadbeefcafebabedeadbeefcafebabe",
        "token: 918273645546372819",
        "bearer: 'AbCdEfGhIjKlMn'",
    ] {
        let shown = reply_text(text);
        let hidden = shown.trim_end_matches(['"', '\'']);
        assert!(hidden.ends_with("[redacted]"), "{shown}");
    }
}
