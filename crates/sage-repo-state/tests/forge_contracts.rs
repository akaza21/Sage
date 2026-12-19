//! Contracts for the contained `gh` adapter, driven through a real
//! `gh`-shaped executable: this test binary re-runs itself as `gh` when the
//! allowlisted `GH_CONFIG_DIR` holds a `fake-gh.json` script. Real
//! `RepoStateService`, real SQLite, real Git; nothing in Sage is mocked.
//!
//! 1. A pull request `gh` later reports `MERGED` turns Merged in every chat
//!    that links it, in memory and in `settings.db`, after one refresh.
//! 2. Missing `gh`, signed-out `gh` and a rate limit classify into their
//!    `ForgeStatus`, never overwrite a known state, and leak no token.
//! 3. 25 pull requests across 2 repositories refresh in at most 4 GraphQL
//!    calls; owner/repo travel only as validated `-F` variables.
//! 4. A known non-GitHub remote yields `NonGitHubRemote` with no `gh` process.

use std::{
    collections::HashMap,
    ffi::OsString,
    io::Write as _,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use sage_repo_state::{
    ForgeStatus, GhConfig, RefreshReason, RepoStateConfig, RepoStateService, RootSpec,
    parse_pr_url, parse_remote_url,
};
use sage_test_support::TestTempDir;
use sage_workbench_store::{PullRequestState, SettingsStore};
use serde_json::{Value, json};

const SCRIPT: &str = "fake-gh.json";
const CALLS: &str = "calls.log";
const TOKEN: &str = "ghp_FAKEtoken0123456789abcdefABCDEF";

fn main() {
    if let Some(dir) = std::env::var_os("GH_CONFIG_DIR").map(PathBuf::from)
        && dir.join(SCRIPT).is_file()
    {
        std::process::exit(fake_gh(&dir));
    }
    for (name, contract) in [
        (
            "merged_refresh_reaches_every_linked_chat",
            merged_refresh_reaches_every_linked_chat as fn(),
        ),
        (
            "failures_classify_without_overwriting_or_leaking",
            failures_classify_without_overwriting_or_leaking,
        ),
        (
            "batches_stay_within_four_graphql_calls",
            batches_stay_within_four_graphql_calls,
        ),
        (
            "non_github_remote_starts_no_gh",
            non_github_remote_starts_no_gh,
        ),
    ] {
        contract();
        let _ = writeln!(std::io::stdout(), "test {name} ... ok");
    }
}

/// The `gh` stand-in: logs its argv and answers from the script.
fn fake_gh(dir: &Path) -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let script: Value = serde_json::from_slice(&std::fs::read(dir.join(SCRIPT)).unwrap()).unwrap();
    let line = format!("{}\n", serde_json::to_string(&args).unwrap());
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(CALLS))
        .unwrap();
    log.write_all(line.as_bytes()).unwrap();
    match args.first().map(String::as_str) {
        Some("--version") => {
            let _ = writeln!(std::io::stdout(), "gh version 2.70.0");
        }
        Some("auth") if script["auth"] == "ok" => {}
        Some("auth") => {
            let _ = writeln!(
                std::io::stderr(),
                "You are not logged into any GitHub hosts. To log in, run: gh auth login"
            );
            return 1;
        }
        Some("api") => match script["graphql"].as_str() {
            Some("ratelimit") => {
                let _ = writeln!(
                    std::io::stderr(),
                    "GraphQL: API rate limit exceeded for user ID 1."
                );
                return 1;
            }
            Some("leak") => {
                let token = std::env::var("GH_TOKEN").unwrap_or_default();
                let _ = writeln!(
                    std::io::stderr(),
                    "HTTP 502: upstream failed for token {token}"
                );
                return 1;
            }
            _ => {
                let _ = writeln!(std::io::stdout(), "{}", graphql_answer(&args, &script));
            }
        },
        _ => return 2,
    }
    0
}

fn graphql_answer(args: &[String], script: &Value) -> Value {
    let field = |prefix: &str| {
        args.iter()
            .find_map(|a| a.strip_prefix(prefix))
            .unwrap_or_default()
            .to_owned()
    };
    let (query, owner, repo) = (field("query="), field("o="), field("r="));
    let mut repository = serde_json::Map::new();
    for piece in query.split(['{', ' ']) {
        let Some((alias, _)) = piece.split_once(":pullRequest(") else {
            continue;
        };
        let Some(number) = alias.strip_prefix('p').and_then(|n| n.parse::<u64>().ok()) else {
            continue;
        };
        let state = &script["prs"][format!("{owner}/{repo}#{number}")];
        repository.insert(alias.to_owned(), node(&owner, &repo, number, state));
    }
    if !field("h=").is_empty() {
        repository.insert("branchPulls".into(), json!({ "nodes": [] }));
    }
    json!({ "data": { "repository": repository } })
}

fn node(owner: &str, repo: &str, number: u64, state: &Value) -> Value {
    if state.is_null() {
        return Value::Null;
    }
    json!({
        "number": number, "title": format!("PR {number}"), "state": state, "isDraft": false,
        "url": format!("https://github.com/{owner}/{repo}/pull/{number}"),
        "headRefName": "feature", "baseRefName": "main", "author": { "login": "octo" },
        "bodyText": "body", "mergedAt": null, "closedAt": null, "updatedAt": "2026-12-01T10:00:00Z"
    })
}

struct Harness {
    _dir: TestTempDir,
    config_dir: PathBuf,
    runtime: tokio::runtime::Runtime,
    settings: SettingsStore,
    service: RepoStateService,
}

impl Harness {
    fn new(script: Value, program: Option<PathBuf>, roots: HashMap<String, PathBuf>) -> Self {
        let dir = TestTempDir::new("repo-state-forge");
        let config_dir = dir.path().join("gh");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::write(config_dir.join(SCRIPT), script.to_string()).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let settings = SettingsStore::open(&dir.path().join("settings.db")).unwrap();
        let service = RepoStateService::new(RepoStateConfig {
            runtime: runtime.handle().clone(),
            roots: Arc::new(move |id: &str| {
                Ok(roots
                    .get(id)
                    .map(|p| {
                        vec![RootSpec {
                            root_id: "r".into(),
                            path: p.clone(),
                        }]
                    })
                    .unwrap_or_default())
            }),
            settings: Some(settings.clone()),
            gh: GhConfig {
                program: program.unwrap_or_else(|| std::env::current_exe().unwrap()),
                env_overrides: vec![
                    ("GH_CONFIG_DIR".into(), OsString::from(&config_dir)),
                    ("GH_TOKEN".into(), OsString::from(TOKEN)),
                    ("SAGE_NOT_ALLOWLISTED".into(), OsString::from("x")),
                ],
                timeout: Duration::from_secs(10),
            },
            events: Arc::new(|_| {}),
        });
        Self {
            _dir: dir,
            config_dir,
            runtime,
            settings,
            service,
        }
    }

    fn script(&self, script: Value) {
        std::fs::write(self.config_dir.join(SCRIPT), script.to_string()).unwrap();
    }

    fn calls(&self) -> Vec<Vec<String>> {
        std::fs::read_to_string(self.config_dir.join(CALLS))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn state(&self, chat: &str) -> Vec<PullRequestState> {
        self.service
            .chat_pull_requests(chat)
            .iter()
            .map(|p| p.state)
            .collect()
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..300 {
        if done() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {what}");
}

fn merged_refresh_reaches_every_linked_chat() {
    let url = "https://github.com/octo/app/pull/7".to_owned();
    let h = Harness::new(
        json!({ "auth": "ok", "prs": { "octo/app#7": "OPEN" } }),
        None,
        HashMap::new(),
    );
    h.service
        .link_chat_pull_requests("chat-a", std::slice::from_ref(&url));
    h.service
        .link_chat_pull_requests("chat-b", &[format!("{url}/files#diff")]);
    wait_until("open", || {
        h.state("chat-a") == [PullRequestState::Open]
            && h.state("chat-b") == [PullRequestState::Open]
    });

    h.script(json!({ "auth": "ok", "prs": { "octo/app#7": "MERGED" } }));
    h.service.refresh_chat_pull_requests("chat-a");
    wait_until("merged everywhere", || {
        h.state("chat-b") == [PullRequestState::Merged]
            && h.settings
                .list_chat_pull_requests("chat-b")
                .unwrap()
                .first()
                .map(|p| p.state)
                == Some(PullRequestState::Merged)
    });
    assert_eq!(h.state("chat-a"), [PullRequestState::Merged]);
    let calls = h.calls();
    let graphql = calls.iter().filter(|c| c[0] == "api").count();
    assert_eq!(graphql, 2, "one batched call per refresh window: {calls:?}");
}

fn failures_classify_without_overwriting_or_leaking() {
    let url = "https://github.com/octo/app/pull/9".to_owned();
    let h = Harness::new(
        json!({ "auth": "ok", "prs": { "octo/app#9": "OPEN" } }),
        None,
        HashMap::new(),
    );
    h.service
        .link_chat_pull_requests("chat", std::slice::from_ref(&url));
    wait_until("open", || h.state("chat") == [PullRequestState::Open]);

    for (graphql, expect) in [("leak", None), ("ratelimit", Some("rate"))] {
        h.script(json!({ "auth": "ok", "graphql": graphql }));
        h.service.refresh_chat_pull_requests("chat");
        wait_until(graphql, || {
            h.service.chat_pull_requests("chat")[0]
                .last_error
                .as_deref()
                .is_some_and(|e| {
                    expect.is_none_or(|needle| e.to_ascii_lowercase().contains(needle))
                })
        });
        let record = &h.service.chat_pull_requests("chat")[0];
        assert_eq!(
            record.state,
            PullRequestState::Open,
            "a failure never overwrites state"
        );
        let persisted = format!("{:?}", h.settings.list_chat_pull_requests("chat").unwrap());
        assert!(!format!("{record:?}").contains(TOKEN) && !persisted.contains(TOKEN));
    }
    assert!(matches!(
        h.service.forge_status("github.com"),
        ForgeStatus::RateLimited { .. }
    ));

    let signed_out = Harness::new(json!({ "auth": "no" }), None, HashMap::new());
    signed_out
        .service
        .link_chat_pull_requests("chat", std::slice::from_ref(&url));
    wait_until("signed out", || {
        signed_out.service.forge_status("github.com") == ForgeStatus::NotAuthenticated
    });
    assert!(
        signed_out.calls().iter().all(|c| c[0] != "api"),
        "no GraphQL while signed out"
    );
    assert_eq!(signed_out.state("chat"), [PullRequestState::Unknown]);

    let missing = Harness::new(
        json!({}),
        Some(PathBuf::from("sage-no-such-gh-binary")),
        HashMap::new(),
    );
    missing.service.link_chat_pull_requests("chat", &[url]);
    wait_until("missing", || {
        missing.service.forge_status("github.com") == ForgeStatus::GhMissing
    });
    assert!(
        missing.service.chat_pull_requests("chat")[0]
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("not installed"))
    );
}

fn batches_stay_within_four_graphql_calls() {
    let mut prs = serde_json::Map::new();
    let mut urls = Vec::new();
    for n in 1..=25_u64 {
        let repo = if n <= 22 { "one" } else { "two" };
        prs.insert(format!("octo/{repo}#{n}"), json!("OPEN"));
        urls.push(format!("https://github.com/octo/{repo}/pull/{n}"));
    }
    let h = Harness::new(json!({ "auth": "ok", "prs": prs }), None, HashMap::new());
    for (index, chunk) in urls.chunks(5).enumerate() {
        h.service
            .link_chat_pull_requests(&format!("chat-{index}"), chunk);
    }
    let all_open = || {
        (0..5).all(|i| {
            h.state(&format!("chat-{i}"))
                .iter()
                .all(|s| *s == PullRequestState::Open)
        })
    };
    wait_until("25 open", all_open);
    let graphql_calls = || h.calls().into_iter().filter(|c| c[0] == "api").count();
    let before = graphql_calls();
    h.service.refresh_all_pull_requests();
    wait_until("forced refresh", || graphql_calls() >= before + 3);
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        graphql_calls() - before <= 4,
        "25 PRs in 2 repos: at most 4 GraphQL calls"
    );

    for call in h.calls().into_iter().filter(|c| c[0] == "api") {
        let query = call.iter().find(|a| a.starts_with("query=")).unwrap();
        assert!(
            !query.contains("octo"),
            "owner/repo never interpolated: {query}"
        );
        assert!(call.windows(2).any(|w| w[0] == "-F" && w[1] == "o=octo"));
    }
    for hostile in [
        "https://github.com/octo;rm -rf/app/pull/1",
        "https://github.com/$(id)/app/pull/1",
        "https://github.com/octo/app\"){x}/pull/1",
        &format!("https://github.com/{}/app/pull/1", "a".repeat(101)),
        "https://github.com/octo/app/pull/0",
    ] {
        assert!(parse_pr_url(hostile).is_none(), "{hostile}");
    }
    assert!(parse_remote_url("git@github.com:octo/app;x.git").is_none());
}

fn non_github_remote_starts_no_gh() {
    let root = sage_git::test_fixture::committed_repository("repo-state-gitlab", "initial");
    sage_git::test_fixture::git(
        &root,
        &["remote", "add", "origin", "git@gitlab.com:octo/app.git"],
    );
    let h = Harness::new(
        json!({ "auth": "ok" }),
        None,
        HashMap::from([("p".into(), root)]),
    );
    h.runtime.block_on(
        h.service
            .refresh_and_wait("p", RefreshReason::ProjectActivated),
    );
    h.service.subscribe_branch_pull_requests(Some("p"));
    wait_until("branch target", || h.service.branch_forge("p").is_some());
    assert_eq!(
        h.service.branch_forge("p"),
        Some(("gitlab.com".into(), ForgeStatus::NonGitHubRemote))
    );
    assert!(parse_pr_url("https://gitlab.com/octo/app/pull/1").is_none());
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        h.calls().is_empty(),
        "no gh process for a non-GitHub remote"
    );
}
