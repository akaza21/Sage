//! PR polling contracts:
//! 1. Working-tree refresh keeps `ref_stamp` stable without spawning `gh`.
//! 2. `window_focused` PR refreshes cap at `MAX_BATCHES_PER_TICK` (4) and prioritize active branch PR.
//! 3. `GhMissing` and `NotAuthenticated` honor the 60s Alt-Tab re-probe cooldown.

use std::{
    collections::HashMap,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use sage_git::test_fixture::{committed_repository, git};
use sage_repo_state::{
    ForgeStatus, GhConfig, RefreshReason, RepoStateConfig, RepoStateService, RootSpec,
};
use sage_test_support::{TestTempDir, test_wait};
use sage_workbench_store::SettingsStore;

fn compile_fake_gh(dir: &Path) -> PathBuf {
    let src = dir.join("fake_gh.rs");
    let exe = dir.join(format!("fake_gh{}", std::env::consts::EXE_SUFFIX));
    let code = r#"
use std::{env, fs, io::Write, path::PathBuf};
fn main() {
    let dir = PathBuf::from(env::var_os("GH_CONFIG_DIR").unwrap());
    let args: Vec<String> = env::args().skip(1).collect();
    fs::OpenOptions::new().create(true).append(true).open(dir.join("calls.log")).unwrap().write_all(format!("{}\n", args.join(" ")).as_bytes()).unwrap();
    let ok = fs::read_to_string(dir.join("auth.txt")).unwrap_or_default().trim() == "ok";
    match args.first().map(String::as_str) {
        Some("--version") => println!("gh version 2.70.0"),
        Some("auth") if ok => {}
        Some("auth") => { eprintln!("To log in, run: gh auth login"); std::process::exit(1); }
        Some("api") => {
            let f = |p: &str| args.iter().find_map(|a| a.strip_prefix(p)).unwrap_or("").to_owned();
            let (q, o, r, h) = (f("query="), f("o="), f("r="), f("h="));
            let node = |k: &str, n: &str, b: &str| format!("\"{k}\":{{\"number\":{n},\"title\":\"PR {n}\",\"state\":\"OPEN\",\"isDraft\":false,\"url\":\"https://github.com/{o}/{r}/pull/{n}\",\"headRefName\":\"{b}\",\"baseRefName\":\"main\",\"author\":null,\"bodyText\":\"b\",\"mergedAt\":null,\"closedAt\":null,\"updatedAt\":\"2026-12-01T10:00:00Z\",\"reviewDecision\":null,\"commits\":{{\"nodes\":[]}}}}");
            let mut items: Vec<String> = q.split(['{', ' ']).filter_map(|p| p.split_once(":pullRequest(")).filter_map(|(a, _)| a.strip_prefix('p').map(|n| node(a, n, "f"))).collect();
            if !h.is_empty() { items.push(format!("\"branchPulls\":{{\"nodes\":[{}]}}", node("x", "77", &h).trim_start_matches("\"x\":"))); }
            println!("{{\"data\":{{\"repository\":{{{}}}}}}}", items.join(","));
        }
        _ => std::process::exit(2),
    }
}
"#;
    fs::write(&src, code).unwrap();
    assert!(
        std::process::Command::new("rustc")
            .arg(&src)
            .arg("-o")
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    exe
}

fn service(
    rt: &tokio::runtime::Runtime,
    program: PathBuf,
    cfg: &Path,
    settings: Option<SettingsStore>,
    roots: Vec<(&str, PathBuf)>,
) -> RepoStateService {
    let map: HashMap<String, PathBuf> = roots.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
    RepoStateService::new(RepoStateConfig {
        runtime: rt.handle().clone(),
        roots: Arc::new(move |id| {
            Ok(map
                .get(id)
                .map(|p| RootSpec {
                    root_id: "r".into(),
                    path: p.clone(),
                })
                .into_iter()
                .collect())
        }),
        settings,
        gh: GhConfig {
            program,
            env_overrides: vec![("GH_CONFIG_DIR".into(), OsString::from(cfg))],
            timeout: Duration::from_secs(10),
        },
        events: Arc::new(|_| {}),
    })
}

fn calls(cfg: &Path) -> Vec<String> {
    fs::read_to_string(cfg.join("calls.log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn working_tree_refresh_keeps_ref_stamp_stable_without_spawning_gh() {
    let dir = TestTempDir::new("pr-polling-wt");
    let cfg = dir.path().join("gh");
    fs::create_dir_all(&cfg).unwrap();
    fs::write(cfg.join("auth.txt"), "ok").unwrap();
    let repo = committed_repository("pr-polling-repo", "seed");
    git(&repo, &["branch", "-M", "main"]);
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/octo/zzz-active.git",
        ],
    );
    let rt = tokio::runtime::Runtime::new().unwrap();
    let svc = service(
        &rt,
        compile_fake_gh(dir.path()),
        &cfg,
        None,
        vec![("p", repo.clone())],
    );

    let s1 = rt
        .block_on(svc.refresh_and_wait("p", RefreshReason::ProjectActivated))
        .unwrap();
    let (stamp1, calls1) = (svc.ref_stamp("p").unwrap(), calls(&cfg).len());
    fs::write(repo.join("readme.txt"), "working tree edit\n").unwrap();
    let s2 = rt
        .block_on(svc.refresh_and_wait("p", RefreshReason::WorkspaceEdit))
        .unwrap();
    assert!(s2.generation > s1.generation && s2.status.roots[0].changes.len() == 1);
    assert_eq!(
        (svc.ref_stamp("p").unwrap(), calls(&cfg).len()),
        (stamp1, calls1)
    );
}

#[test]
fn focus_refresh_caps_batches_at_four_and_prioritizes_active_branch_pr() {
    let dir = TestTempDir::new("pr-polling-focus");
    let cfg = dir.path().join("gh");
    fs::create_dir_all(&cfg).unwrap();
    fs::write(cfg.join("auth.txt"), "ok").unwrap();
    let gh = compile_fake_gh(dir.path());
    let settings = SettingsStore::open(&dir.path().join("settings.db")).unwrap();
    let repo = committed_repository("pr-polling-branch", "seed");
    git(&repo, &["branch", "-M", "feature"]);
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/octo/zzz-active.git",
        ],
    );
    let rt = tokio::runtime::Runtime::new().unwrap();

    let seeder = service(
        &rt,
        PathBuf::from("sage-nonexistent-gh-bin"),
        &cfg,
        Some(settings.clone()),
        vec![],
    );
    for i in 0..6 {
        seeder.link_chat_pull_requests(
            &format!("chat-{i}"),
            &[format!("https://github.com/octo/aaa-repo-{i}/pull/1")],
        );
    }
    test_wait::until("6 links persisted", || {
        settings
            .load_chat_pull_request_links()
            .is_ok_and(|r| r.len() == 6)
    });
    drop(seeder);

    let svc = service(&rt, gh, &cfg, Some(settings), vec![("active", repo)]);
    test_wait::until("6 links restored", || svc.linked_pull_requests().len() == 6);
    rt.block_on(svc.refresh_and_wait("active", RefreshReason::ProjectActivated));
    svc.subscribe_branch_pull_requests(Some("active"));
    test_wait::until("4 batches fetched", || {
        svc.branch_pull_requests("active")
            .first()
            .is_some_and(|r| r.number == 77)
            && svc
                .linked_pull_requests()
                .values()
                .flatten()
                .filter(|r| r.fetched_at_ms.is_some())
                .count()
                >= 3
            && calls(&cfg).iter().filter(|l| l.starts_with("api ")).count() >= 4
    });
    std::thread::sleep(Duration::from_millis(150));
    let api_calls: Vec<_> = calls(&cfg)
        .into_iter()
        .filter(|l| l.starts_with("api "))
        .collect();
    assert_eq!(api_calls.len(), 4, "{api_calls:?}");
    assert_eq!(
        svc.linked_pull_requests()
            .values()
            .flatten()
            .filter(|r| r.fetched_at_ms.is_some())
            .count(),
        3
    );
    assert!(
        api_calls.iter().any(|l| l.contains("r=zzz-active")),
        "{api_calls:?}"
    );

    let before = calls(&cfg).len();
    svc.window_focused(Some("active"));
    test_wait::until("remaining 3 fetched", || {
        calls(&cfg)[before..]
            .iter()
            .filter(|l| l.starts_with("api "))
            .count()
            >= 3
            && svc
                .linked_pull_requests()
                .values()
                .flatten()
                .all(|r| r.fetched_at_ms.is_some())
    });
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(
        calls(&cfg)[before..]
            .iter()
            .filter(|l| l.starts_with("api "))
            .count(),
        3
    );
}

#[test]
fn gh_missing_and_not_authenticated_respect_sixty_second_alt_tab_cooldown() {
    let dir = TestTempDir::new("pr-polling-cooldown");
    let cfg = dir.path().join("gh");
    fs::create_dir_all(&cfg).unwrap();
    fs::write(cfg.join("auth.txt"), "no").unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let url = vec!["https://github.com/octo/app/pull/1".to_owned()];

    let svc_auth = service(&rt, compile_fake_gh(dir.path()), &cfg, None, vec![]);
    svc_auth.link_chat_pull_requests("chat", &url);
    test_wait::until("not auth", || {
        svc_auth.forge_status("github.com") == ForgeStatus::NotAuthenticated
    });
    let n = calls(&cfg).len();
    svc_auth.window_focused(None);
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(
        (svc_auth.forge_status("github.com"), calls(&cfg).len()),
        (ForgeStatus::NotAuthenticated, n)
    );

    let svc_missing = service(
        &rt,
        PathBuf::from("sage-nonexistent-gh-bin"),
        &cfg,
        None,
        vec![],
    );
    svc_missing.link_chat_pull_requests("chat", &url);
    test_wait::until("gh missing", || {
        svc_missing.forge_status("github.com") == ForgeStatus::GhMissing
    });
    svc_missing.window_focused(None);
    assert_eq!(
        svc_missing.forge_status("github.com"),
        ForgeStatus::GhMissing
    );
}
