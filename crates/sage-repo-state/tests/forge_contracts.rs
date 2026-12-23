//! Contracts for the contained `gh` adapter, driven through a real
//! `gh`-shaped executable: this test binary re-runs itself as `gh` when the
//! allowlisted `GH_CONFIG_DIR` holds a `fake-gh.json` script. Real
//! `RepoStateService`, real SQLite, real Git; nothing in Sage is mocked.
//!
//! 1. A pull request `gh` later reports `MERGED` turns Merged in every chat
//!    that links it, in memory and in `settings.db`, after one refresh.
//! 2. Missing `gh`, signed-out `gh` and a rate limit classify into their
//!    `ForgeStatus`, never overwrite a known state, and leak no token —
//!    however it is delimited; window focus keeps an unexpired rate limit.
//! 3. 25 pull requests across 2 repositories refresh in at most 4 GraphQL
//!    calls; owner/repo travel only as validated `-F` variables.
//! 4. A known non-GitHub remote yields `NonGitHubRemote` with no `gh` process.
//! 5. Switching or unsubscribing the branch while its query is in flight
//!    never shows the stale branch's pull requests; the new one fetches at once.
//! 6. Partial GraphQL errors preserve known state (and branch PRs) while true
//!    `NOT_FOUND` aliases resolve to `NotFound`.
//! 7. Capacity bounds never accept/persist invisible links, and oversized
//!    batches recover without `bodyText` (or report truncation explicitly);
//!    rescanning 8 existing links plus a 9th admits the 9th.

use std::{
    collections::HashMap,
    ffi::OsString,
    io::Write as _,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use sage_repo_state::{
    ForgeStatus, GhConfig, RefreshReason, RepoStateConfig, RepoStateEvent, RepoStateService,
    RootSpec, parse_pr_url, parse_remote_url,
};
use sage_test_support::TestTempDir;
use sage_workbench_store::{PullRequestReview, PullRequestState, SettingsStore};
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
        (
            "branch_switch_mid_flight_never_leaks_stale_prs",
            branch_switch_mid_flight_never_leaks_stale_prs,
        ),
        (
            "partial_error_preserves_state_and_distinguishes_not_found",
            partial_error_preserves_state_and_distinguishes_not_found,
        ),
        (
            "capacity_large_batch_and_rescan_bounds",
            capacity_large_batch_and_rescan_bounds,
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
            Some("partial") => {
                let mut answer = graphql_answer(&args, &script);
                answer["errors"] = json!([
                    {"type": "INTERNAL", "message": "temporary failure", "path": ["repository", "p7"]},
                    {"type": "NOT_FOUND", "message": "Could not resolve PR 9", "path": ["repository", "p9"]}
                ]);
                let _ = writeln!(std::io::stdout(), "{answer}");
                return 1;
            }
            Some("branch_partial") => {
                let mut answer = graphql_answer(&args, &script);
                answer["data"]["repository"]["branchPulls"] = Value::Null;
                answer["errors"] = json!([
                    {"type": "INTERNAL", "message": "branch lookup timeout", "path": ["repository", "branchPulls"]}
                ]);
                let _ = writeln!(std::io::stdout(), "{answer}");
                return 1;
            }
            Some("large") => {
                let mut answer = graphql_answer(&args, &script);
                if args.iter().any(|a| a.contains("bodyText")) {
                    for item in answer["data"]["repository"]
                        .as_object_mut()
                        .unwrap()
                        .values_mut()
                    {
                        item["bodyText"] = json!("a".repeat(35_000));
                    }
                }
                let _ = writeln!(std::io::stdout(), "{answer}");
            }
            Some("always_huge") => {
                let pad = "x".repeat(280 * 1024);
                let _ = writeln!(std::io::stdout(), "{{\"data\":{{\"pad\":\"{pad}\"}}}}");
            }
            Some("ratelimit") => {
                let _ = writeln!(
                    std::io::stderr(),
                    "GraphQL: API rate limit exceeded for user ID 1."
                );
                return 1;
            }
            Some("shaped") => {
                let _ = writeln!(
                    std::io::stderr(),
                    "HTTP 502: token=ghp_{0} url=https://gho_{0}@github.com\tgithub_pat_{0}\n",
                    "Other0123456789abcdefXYZ"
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
                if args.iter().any(|a| a.starts_with("h=")) {
                    let delay = script["delay_ms"].as_u64().unwrap_or(0);
                    std::thread::sleep(Duration::from_millis(delay));
                }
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
        let mut item = node(&owner, &repo, number, state);
        if !query.contains("bodyText")
            && let Some(obj) = item.as_object_mut()
        {
            obj.remove("bodyText");
        }
        repository.insert(alias.to_owned(), item);
    }
    if !field("h=").is_empty() {
        let nodes: Vec<Value> = script["branch"][format!("{owner}/{repo}")]
            .as_u64()
            .map(|n| node(&owner, &repo, n, &json!("OPEN")))
            .into_iter()
            .collect();
        repository.insert("branchPulls".into(), json!({ "nodes": nodes }));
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
        "bodyText": "body", "mergedAt": null, "closedAt": null, "updatedAt": "2026-12-01T10:00:00Z",
        "reviewDecision": "CHANGES_REQUESTED",
        "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "contexts": {
            "checkRunCountsByState": [
                { "state": "SUCCESS", "count": 14 }, { "state": "SKIPPED", "count": 2 },
                { "state": "TIMED_OUT", "count": 1 }, { "state": "IN_PROGRESS", "count": 3 }
            ],
            "statusContextCountsByState": [{ "state": "ERROR", "count": 1 }]
        } } } }] }
    })
}

struct Harness {
    _dir: TestTempDir,
    config_dir: PathBuf,
    runtime: tokio::runtime::Runtime,
    settings: SettingsStore,
    service: RepoStateService,
    pr_events: Arc<AtomicUsize>,
}

impl Harness {
    fn new(script: Value, program: Option<PathBuf>, roots: HashMap<String, PathBuf>) -> Self {
        let dir = TestTempDir::new("repo-state-forge");
        let config_dir = dir.path().join("gh");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::write(config_dir.join(SCRIPT), script.to_string()).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let settings = SettingsStore::open(&dir.path().join("settings.db")).unwrap();
        let pr_events = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&pr_events);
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
            events: Arc::new(move |ev| {
                if matches!(ev, RepoStateEvent::PullRequestsChanged) {
                    counter.fetch_add(1, Ordering::Release);
                }
            }),
        });
        Self {
            _dir: dir,
            config_dir,
            runtime,
            settings,
            service,
            pr_events,
        }
    }

    fn pr_events(&self) -> usize {
        self.pr_events.load(Ordering::Acquire)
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

    for (graphql, expect) in [
        ("leak", None),
        ("shaped", Some("token=[redacted]")),
        ("ratelimit", Some("rate")),
    ] {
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
        for text in [format!("{record:?}"), persisted] {
            assert!(
                ["ghp_", "gho_", "github_pat_"]
                    .iter()
                    .all(|p| !text.contains(p)),
                "{text}"
            );
        }
    }
    h.service.window_focused(None);
    assert!(
        matches!(
            h.service.forge_status("github.com"),
            ForgeStatus::RateLimited { .. }
        ),
        "focus keeps an unexpired rate limit"
    );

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

fn branch_switch_mid_flight_never_leaks_stale_prs() {
    let repo = |name: &str| {
        let root = sage_git::test_fixture::committed_repository("repo-state-branch", "initial");
        let url = format!("https://github.com/octo/{name}.git");
        sage_git::test_fixture::git(&root, &["remote", "add", "origin", &url]);
        root
    };
    let h = Harness::new(
        json!({ "auth": "ok", "delay_ms": 600, "branch": { "octo/one": 11, "octo/two": 22 } }),
        None,
        HashMap::from([("p1".into(), repo("one")), ("p2".into(), repo("two"))]),
    );
    for project in ["p1", "p2"] {
        h.runtime.block_on(
            h.service
                .refresh_and_wait(project, RefreshReason::ProjectActivated),
        );
    }
    let numbers = |project: &str| -> Vec<u64> {
        let prs = h.service.branch_pull_requests(project);
        prs.iter().map(|p| p.number).collect()
    };

    // Unsubscribed before the subscription resolved: never resurrected.
    h.service.subscribe_branch_pull_requests(Some("p1"));
    h.service.subscribe_branch_pull_requests(None);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(h.service.branch_forge("p1"), None);

    // Switched while p1's query is in flight: p2 shows only its own PR, at once.
    h.service.subscribe_branch_pull_requests(Some("p1"));
    wait_until("p1 in flight", || {
        h.calls().iter().any(|c| c.iter().any(|a| a == "r=one"))
    });
    h.service.subscribe_branch_pull_requests(Some("p2"));
    wait_until("p2 is the branch asked for", || {
        h.service.branch_forge("p2").is_some()
    });
    assert!(h.service.is_finding_branch_pull_requests("p2"));
    wait_until("p2's own branch PR", || numbers("p2") == [22]);
    assert!(!h.service.is_finding_branch_pull_requests("p2"));
    let found = h.service.branch_pull_requests("p2").remove(0);
    let checks = found.checks.unwrap();
    assert_eq!([checks.passed, checks.failed, checks.running], [16, 2, 3]);
    assert_eq!(found.review, Some(PullRequestReview::ChangesRequested));
    assert!(numbers("p1").is_empty());

    for failure in ["leak", "branch_partial"] {
        let answer = json!({ "auth": "ok", "graphql": failure });
        h.script(answer);
        h.service.refresh_branch_pull_requests();
        let failed = || h.service.branch_pull_requests_error("p2").is_some();
        wait_until(failure, failed);
        assert_eq!(numbers("p2"), [22]);
        h.script(json!({ "auth": "ok" }));
        h.service.refresh_branch_pull_requests();
        wait_until("an answer without a pull request", || {
            numbers("p2").is_empty()
        });
        assert_eq!(h.service.branch_pull_requests_error("p2"), None);
        h.script(json!({ "auth": "ok", "branch": { "octo/two": 22 } }));
        h.service.refresh_branch_pull_requests();
        wait_until("the pull request again", || numbers("p2") == [22]);
    }
    h.service.subscribe_branch_pull_requests(None);
    assert!(numbers("p2").is_empty() && h.service.branch_forge("p2").is_none());
}

fn partial_error_preserves_state_and_distinguishes_not_found() {
    let root = sage_git::test_fixture::committed_repository("repo-state-partial", "initial");
    sage_git::test_fixture::git(
        &root,
        &["remote", "add", "origin", "https://github.com/octo/app.git"],
    );
    let h = Harness::new(
        json!({
            "auth": "ok",
            "prs": { "octo/app#7": "OPEN", "octo/app#8": "OPEN", "octo/app#9": "OPEN" },
            "branch": { "octo/app": 11 }
        }),
        None,
        HashMap::from([("p".into(), root)]),
    );
    let urls = [7, 8, 9].map(|n| format!("https://github.com/octo/app/pull/{n}"));
    h.service.link_chat_pull_requests("chat", &urls);
    wait_until("three open", || {
        h.state("chat") == [PullRequestState::Open; 3]
    });
    h.runtime.block_on(
        h.service
            .refresh_and_wait("p", RefreshReason::ProjectActivated),
    );
    h.service.subscribe_branch_pull_requests(Some("p"));
    wait_until("branch PR 11", || {
        h.service
            .branch_pull_requests("p")
            .first()
            .map(|r| r.number)
            == Some(11)
    });

    // C1: partial INTERNAL on #7 preserves Open; sibling #8 -> Merged; confirmed NOT_FOUND on #9 -> NotFound.
    h.script(json!({
        "auth": "ok",
        "graphql": "partial",
        "prs": { "octo/app#8": "MERGED" },
        "branch": { "octo/app": 11 }
    }));
    h.service.refresh_chat_pull_requests("chat");
    wait_until("sibling merged and #9 not found", || {
        let records = h.service.chat_pull_requests("chat");
        records.len() == 3
            && records
                .iter()
                .any(|r| r.number == 8 && r.state == PullRequestState::Merged)
            && records
                .iter()
                .any(|r| r.number == 9 && r.state == PullRequestState::NotFound)
    });
    let records = h.service.chat_pull_requests("chat");
    let pr7 = records
        .iter()
        .find(|r| r.number == 7)
        .expect("PR #7 must stay linked");
    assert_eq!(
        pr7.state,
        PullRequestState::Open,
        "transient alias error must preserve known state"
    );
    assert!(
        pr7.last_error.is_some(),
        "transient alias error must record last_error"
    );
    wait_until("persisted #7 stays Open", || {
        h.settings
            .list_chat_pull_requests("chat")
            .unwrap()
            .into_iter()
            .find(|r| r.number == 7)
            .is_some_and(|r| r.state == PullRequestState::Open && r.last_error.is_some())
    });

    // C1 branch (R3-N3): wait for PullRequestsChanged from apply(), not a fixed sleep.
    h.script(json!({ "auth": "ok", "graphql": "branch_partial", "prs": {} }));
    let events_before = h.pr_events();
    h.service.refresh_branch_pull_requests();
    wait_until("branch_partial applied", || h.pr_events() > events_before);
    assert_eq!(
        h.service
            .branch_pull_requests("p")
            .first()
            .map(|r| r.number),
        Some(11),
        "branchPulls GraphQL error must preserve existing branch PRs"
    );
}

fn capacity_large_batch_and_rescan_bounds() {
    // C2: full registry evicts LRU entry so a new chat's PR #257 is admitted, visible,
    // persisted, and restored on restart while memory stays capped at 256 entries / 512 chats.
    let cap = Harness::new(json!({ "auth": "no" }), None, HashMap::new());
    for i in 0..32 {
        let urls: Vec<_> = (1..=8)
            .map(|n| format!("https://github.com/octo/app/pull/{}", 8 * i + n))
            .collect();
        assert!(
            cap.service
                .link_chat_pull_requests(&format!("chat{i}"), &urls)
        );
    }
    assert_eq!(
        cap.service
            .linked_pull_requests()
            .values()
            .map(Vec::len)
            .sum::<usize>(),
        256
    );
    wait_until("256 initial links persisted", || {
        cap.settings.load_chat_pull_request_links().unwrap().len() == 256
    });
    std::thread::sleep(Duration::from_millis(5));
    let accepted = cap
        .service
        .link_chat_pull_requests("new", &["https://github.com/octo/app/pull/257".to_owned()]);
    assert!(
        accepted
            && cap
                .service
                .chat_pull_requests("new")
                .first()
                .map(|r| r.number)
                == Some(257),
        "link 257 must evict LRU and be visible immediately"
    );
    assert!(
        cap.service
            .linked_pull_requests()
            .values()
            .map(Vec::len)
            .sum::<usize>()
            <= 256,
        "in-memory entry cap must stay <= 256 after LRU eviction"
    );
    wait_until("all 257 links persisted", || {
        cap.settings.load_chat_pull_request_links().unwrap().len() == 257
    });
    let persisted_pr_order: Vec<(String, u64)> = cap
        .settings
        .load_chat_pull_request_links()
        .unwrap()
        .into_iter()
        .map(|(cid, r)| (cid, r.number))
        .collect();
    assert_eq!(persisted_pr_order[0].1, 257);
    let (oldest_restored_chat_id, oldest_restored_pr) = persisted_pr_order[255].clone();

    // Restart against the same settings.db: PR #257 (newest link) must still be visible.
    let restart_events = Arc::new(AtomicUsize::new(0));
    let restart_counter = Arc::clone(&restart_events);
    let restarted = RepoStateService::new(RepoStateConfig {
        runtime: cap.runtime.handle().clone(),
        roots: Arc::new(|_| Ok(Vec::new())),
        settings: Some(cap.settings.clone()),
        gh: GhConfig {
            program: PathBuf::from("sage-no-such-gh-binary"),
            env_overrides: Vec::new(),
            timeout: Duration::from_secs(5),
        },
        events: Arc::new(move |ev| {
            if matches!(ev, RepoStateEvent::PullRequestsChanged) {
                restart_counter.fetch_add(1, Ordering::Release);
            }
        }),
    });
    wait_until("restart restore finished", || {
        restart_events.load(Ordering::Acquire) > 0
    });
    assert_eq!(
        restarted
            .chat_pull_requests("new")
            .first()
            .map(|r| r.number),
        Some(257),
        "link 257 must survive restart when SQLite holds >256 links"
    );
    // R4-N1: after restart with a full 256-entry registry, linking #258 must evict
    // the oldest restored PR (256th in newest-first DB order) while keeping newest #257.
    assert!(restarted.link_chat_pull_requests(
        "after-restart",
        &["https://github.com/octo/app/pull/258".to_owned()]
    ));
    assert_eq!(
        restarted
            .chat_pull_requests("new")
            .first()
            .map(|r| r.number),
        Some(257),
        "newest restored PR #257 must not be evicted on first post-restart link"
    );
    assert_eq!(
        restarted
            .chat_pull_requests("after-restart")
            .first()
            .map(|r| r.number),
        Some(258)
    );
    assert!(
        restarted
            .linked_pull_requests()
            .values()
            .flatten()
            .all(|r| r.number != oldest_restored_pr),
        "oldest restored PR #{oldest_restored_pr} must be evicted first after restart"
    );
    // R5-N1 (relink after eviction): re-linking the evicted PR in its original chat hits
    // ON CONFLICT DO UPDATE SET linked_at_ms and moves it ahead of older entries across restart.
    std::thread::sleep(Duration::from_millis(5));
    assert!(restarted.link_chat_pull_requests(
        &oldest_restored_chat_id,
        &[format!(
            "https://github.com/octo/app/pull/{oldest_restored_pr}"
        )]
    ));
    wait_until("relinked evicted PR persisted as newest", || {
        cap.settings
            .load_chat_pull_request_links()
            .unwrap()
            .first()
            .is_some_and(|(cid, r)| {
                cid == &oldest_restored_chat_id && r.number == oldest_restored_pr
            })
    });
    // R5-N2 + R6-N2: a link made live before restore finishes must remain newer than restored rows.
    let race_runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let race_svc = RepoStateService::new(RepoStateConfig {
        runtime: race_runtime.handle().clone(),
        roots: Arc::new(|_| Ok(Vec::new())),
        settings: Some(cap.settings.clone()),
        gh: GhConfig {
            program: PathBuf::from("sage-no-such-gh-binary"),
            env_overrides: Vec::new(),
            timeout: Duration::from_secs(5),
        },
        events: Arc::new(|_| {}),
    });
    assert!(race_svc.link_chat_pull_requests(
        "launch-active",
        &["https://github.com/octo/app/pull/999".to_owned()]
    ));
    let pre_restore_chats: Vec<String> = race_svc.linked_pull_requests().into_keys().collect();
    assert_eq!(
        pre_restore_chats,
        vec!["launch-active".to_owned()],
        "launch-active must be the only linked chat before restore completes"
    );
    race_runtime.block_on(async {
        let restored = async {
            while !race_svc.linked_pull_requests().contains_key("new") {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(15), restored)
            .await
            .expect("race restore finished");
    });
    assert!(race_svc.link_chat_pull_requests(
        "post-launch",
        &["https://github.com/octo/app/pull/1000".to_owned()]
    ));
    assert_eq!(
        race_svc
            .chat_pull_requests("launch-active")
            .first()
            .map(|r| r.number),
        Some(999),
        "live link made before restore must not be evicted before older restored rows"
    );
    assert!(
        race_svc
            .chat_pull_requests(&oldest_restored_chat_id)
            .iter()
            .any(|r| r.number == oldest_restored_pr),
        "relinked previously-evicted PR must survive restart ahead of older entries"
    );

    // C2 + R4-N1 + R5-N3 513th chat & restore cap: seeding 560 chats + 260 PRs caps restore
    // at 512 / 256, and linking chat-513 after restart evicts literal seed-pr-49 while keeping seed-chat-299.
    let seeded = TestTempDir::new("repo-state-restore-cap");
    let seeded_db = SettingsStore::open(&seeded.path().join("settings.db")).unwrap();
    for i in 1..=260_u64 {
        let rec = sage_workbench_store::PullRequestRecord {
            host: "github.com".into(),
            repo: "octo/app".into(),
            number: i,
            url: format!("https://github.com/octo/app/pull/{i}"),
            ..sage_workbench_store::PullRequestRecord::default()
        };
        if i == 49 {
            std::thread::sleep(Duration::from_millis(5));
        }
        seeded_db
            .sync_chat_pull_request_links(&format!("seed-pr-{i}"), std::slice::from_ref(&rec))
            .unwrap();
        if i == 49 {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let shared_rec = sage_workbench_store::PullRequestRecord {
        host: "github.com".into(),
        repo: "octo/app".into(),
        number: 1,
        url: "https://github.com/octo/app/pull/1".into(),
        ..sage_workbench_store::PullRequestRecord::default()
    };
    for c in 0..300 {
        if c == 0 || c == 299 {
            std::thread::sleep(Duration::from_millis(5));
        }
        seeded_db
            .sync_chat_pull_request_links(
                &format!("seed-chat-{c}"),
                std::slice::from_ref(&shared_rec),
            )
            .unwrap();
    }
    let restore_rt = tokio::runtime::Runtime::new().unwrap();
    let restore_events = Arc::new(AtomicUsize::new(0));
    let restore_counter = Arc::clone(&restore_events);
    let restored = RepoStateService::new(RepoStateConfig {
        runtime: restore_rt.handle().clone(),
        roots: Arc::new(|_| Ok(Vec::new())),
        settings: Some(seeded_db),
        gh: GhConfig {
            program: PathBuf::from("sage-no-such-gh-binary"),
            env_overrides: Vec::new(),
            timeout: Duration::from_secs(5),
        },
        events: Arc::new(move |ev| {
            if matches!(ev, RepoStateEvent::PullRequestsChanged) {
                restore_counter.fetch_add(1, Ordering::Release);
            }
        }),
    });
    wait_until("restored capped links", || {
        restore_events.load(Ordering::Acquire) > 0
    });
    let linked = restored.linked_pull_requests();
    assert!(
        linked.len() <= 512,
        "restore must respect MAX_LINKED_CHATS (got {})",
        linked.len()
    );
    let distinct: std::collections::HashSet<_> = linked
        .values()
        .flatten()
        .map(|r| (r.host.clone(), r.repo.clone(), r.number))
        .collect();
    assert!(
        distinct.len() <= 256,
        "restore must respect MAX_ENTRIES (got {})",
        distinct.len()
    );
    assert!(
        restored
            .link_chat_pull_requests("chat-513", &["https://github.com/octo/app/pull/1".into()]),
        "513th active chat must evict LRU chat and succeed"
    );
    let after_513 = restored.linked_pull_requests();
    assert!(after_513.len() <= 512);
    assert_eq!(
        restored
            .chat_pull_requests("chat-513")
            .first()
            .map(|r| r.number),
        Some(1)
    );
    assert!(
        after_513.contains_key("seed-chat-299"),
        "newest restored chat seed-chat-299 must survive 513th chat eviction"
    );
    assert!(
        !after_513.contains_key("seed-pr-49"),
        "oldest restored chat seed-pr-49 must be evicted before newer chats"
    );

    // C3 + R3-N2: preserve existing body_preview across compact fallback, remember compact mode
    // so a second refresh runs in 1 API call, and report explicit limit error on true truncation.
    let mut prs = serde_json::Map::new();
    let urls: Vec<_> = (1..=8)
        .map(|n| {
            prs.insert(format!("octo/app#{n}"), json!("OPEN"));
            format!("https://github.com/octo/app/pull/{n}")
        })
        .collect();
    let large = Harness::new(
        json!({ "auth": "ok", "prs": prs.clone() }),
        None,
        HashMap::new(),
    );
    large.service.link_chat_pull_requests("large", &urls);
    wait_until("initial preview loaded", || {
        large.state("large") == [PullRequestState::Open; 8]
            && large.service.chat_pull_requests("large")[0]
                .body_preview
                .as_deref()
                == Some("body")
    });
    // Now turn on 35 KB bodies -> triggers compact retry once and remembers compact mode.
    large.script(json!({ "auth": "ok", "graphql": "large", "prs": prs.clone() }));
    let ev1 = large.pr_events();
    large.service.refresh_chat_pull_requests("large");
    wait_until("compact fallback applied", || large.pr_events() > ev1);
    assert_eq!(large.state("large"), [PullRequestState::Open; 8]);
    assert_eq!(
        large.service.chat_pull_requests("large")[0]
            .body_preview
            .as_deref(),
        Some("body"),
        "compact fallback must preserve prior body_preview"
    );
    // Second refresh on remembered compact repo must issue only 1 api call and keep preview.
    let api_before = large.calls().into_iter().filter(|c| c[0] == "api").count();
    let mut merged_prs = prs;
    merged_prs.insert("octo/app#1".into(), json!("MERGED"));
    large.script(json!({ "auth": "ok", "graphql": "large", "prs": merged_prs }));
    large.service.refresh_chat_pull_requests("large");
    wait_until("second compact refresh merged #1", || {
        large
            .service
            .chat_pull_requests("large")
            .iter()
            .any(|r| r.number == 1 && r.state == PullRequestState::Merged)
    });
    let api_after = large.calls().into_iter().filter(|c| c[0] == "api").count();
    assert_eq!(
        api_after - api_before,
        1,
        "remembered compact repo must refresh in 1 api call"
    );
    assert_eq!(
        large
            .service
            .chat_pull_requests("large")
            .iter()
            .find(|r| r.number == 1)
            .and_then(|r| r.body_preview.as_deref()),
        Some("body"),
        "remembered compact refresh must retain body_preview"
    );
    // R4-N2: a newly linked small PR in the same compact-mode repo still fetches its initial body_preview.
    let mut with_small_new = merged_prs;
    with_small_new.insert("octo/app#9".into(), json!("OPEN"));
    large.script(json!({ "auth": "ok", "prs": with_small_new }));
    large
        .service
        .link_chat_pull_requests("small-new", &["https://github.com/octo/app/pull/9".into()]);
    wait_until("new PR in compact repo got body_preview", || {
        large
            .service
            .chat_pull_requests("small-new")
            .first()
            .is_some_and(|r| {
                r.state == PullRequestState::Open && r.body_preview.as_deref() == Some("body")
            })
    });
    large.script(json!({ "auth": "ok", "graphql": "always_huge" }));
    large.service.refresh_chat_pull_requests("large");
    wait_until("explicit truncation error", || {
        large
            .service
            .chat_pull_requests("large")
            .iter()
            .find(|r| r.number == 1)
            .and_then(|r| r.last_error.as_deref())
            .is_some_and(|e| {
                e.to_ascii_lowercase().contains("limit")
                    || e.to_ascii_lowercase().contains("truncat")
            })
    });
    assert_eq!(
        large
            .service
            .chat_pull_requests("large")
            .iter()
            .find(|r| r.number == 1)
            .map(|r| r.state),
        Some(PullRequestState::Merged),
        "real truncation must preserve known Merged state"
    );

    // C4 + R5-N1: rescanning 8 existing URLs plus a 9th admits the 9th, and repeated
    // reloads of already-linked URLs do not rewrite SQLite linked_at_ms or reshuffle order.
    let nine: Vec<_> = (1..=9)
        .map(|n| format!("https://github.com/octo/app/pull/{n}"))
        .collect();
    let rescan = Harness::new(json!({ "auth": "no" }), None, HashMap::new());
    assert!(rescan.service.link_chat_pull_requests("rescan", &nine[..8]));
    assert_eq!(rescan.state("rescan").len(), 8);
    assert!(
        rescan.service.link_chat_pull_requests("rescan", &nine),
        "ninth URL must be admitted when first eight are already linked"
    );
    assert!(
        rescan
            .service
            .chat_pull_requests("rescan")
            .iter()
            .any(|r| r.number == 9),
        "eight old links starved the ninth"
    );
    assert!(
        rescan
            .service
            .link_chat_pull_requests("stable", &nine[0..1])
    );
    wait_until("stable #1 persisted", || {
        rescan
            .settings
            .list_chat_pull_requests("stable")
            .unwrap()
            .len()
            == 1
    });
    std::thread::sleep(Duration::from_millis(5));
    assert!(
        rescan
            .service
            .link_chat_pull_requests("stable", &nine[1..2])
    );
    wait_until("stable #2 persisted", || {
        rescan
            .settings
            .list_chat_pull_requests("stable")
            .unwrap()
            .len()
            == 2
    });
    std::thread::sleep(Duration::from_millis(5));
    assert!(
        rescan
            .service
            .link_chat_pull_requests("stable", &nine[2..3])
    );
    wait_until("stable #3 persisted", || {
        rescan
            .settings
            .list_chat_pull_requests("stable")
            .unwrap()
            .len()
            == 3
    });
    let order_before: Vec<u64> = rescan
        .settings
        .list_chat_pull_requests("stable")
        .unwrap()
        .into_iter()
        .map(|r| r.number)
        .collect();
    assert_eq!(order_before, vec![3, 2, 1]);
    // Repeated already-linked calls in REVERSED order ([3, 2, 1]) and re-mentioning oldest #1
    // alone after a 5 ms gap must return false, enqueue zero SQLite writes, and preserve
    // [3, 2, 1] after a subsequent sentinel write lands.
    let reversed_urls = [nine[2].clone(), nine[1].clone(), nine[0].clone()];
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(5));
        assert!(
            !rescan
                .service
                .link_chat_pull_requests("stable", &reversed_urls)
        );
    }
    std::thread::sleep(Duration::from_millis(5));
    assert!(
        !rescan
            .service
            .link_chat_pull_requests("stable", &nine[0..1])
    );
    assert!(
        rescan
            .service
            .link_chat_pull_requests("sentinel", &nine[8..9])
    );
    wait_until("sentinel write persisted", || {
        rescan
            .settings
            .list_chat_pull_requests("sentinel")
            .unwrap()
            .iter()
            .any(|r| r.number == 9)
    });
    let order_after: Vec<u64> = rescan
        .settings
        .list_chat_pull_requests("stable")
        .unwrap()
        .into_iter()
        .map(|r| r.number)
        .collect();
    assert_eq!(
        order_after, order_before,
        "repeated reversed already-linked calls must not rewrite SQLite linked_at_ms or flip order"
    );

    // R6-N1 + R7-N1 + R7-N2: live and restored links share one newest-first order with
    // serialized FIFO persistence and strictly distinct monotonic stamps (zero interleaving or ties).
    // Linking [3, 2, 1] then [4] back-to-back with zero sleep puts #4 at index 0 live and after restart,
    // and a 10-URL C4 continuation keeps the newest PRs at index 0 live and after restart.
    let newest_three = [nine[2].clone(), nine[1].clone(), nine[0].clone()];
    assert!(
        rescan
            .service
            .link_chat_pull_requests("order-parity", &newest_three)
    );
    assert!(
        rescan
            .service
            .link_chat_pull_requests("order-parity", &nine[3..4])
    );
    let live_order: Vec<u64> = rescan
        .service
        .chat_pull_requests("order-parity")
        .into_iter()
        .map(|r| r.number)
        .collect();
    assert_eq!(
        live_order,
        vec![4, 3, 2, 1],
        "newly mentioned PR #4 must appear at index 0 (within Overview's first 3) live"
    );
    let ten_newest_first: Vec<String> = (1..=10)
        .rev()
        .map(|n| format!("https://github.com/octo/app/pull/{n}"))
        .collect();
    assert!(
        rescan
            .service
            .link_chat_pull_requests("cont-order", &ten_newest_first)
    );
    assert!(
        rescan
            .service
            .link_chat_pull_requests("cont-order", &ten_newest_first)
    );
    let cont_live: Vec<u64> = rescan
        .service
        .chat_pull_requests("cont-order")
        .into_iter()
        .map(|r| r.number)
        .collect();
    assert_eq!(
        cont_live,
        vec![10, 9, 8, 7, 6, 5, 4, 3, 2, 1],
        "C4 >8 continuation must place older PRs behind existing links, never at index 0"
    );
    wait_until("order-parity and cont-order persisted", || {
        rescan
            .settings
            .list_chat_pull_requests("order-parity")
            .unwrap()
            .len()
            == 4
            && rescan
                .settings
                .list_chat_pull_requests("cont-order")
                .unwrap()
                .len()
                == 10
    });
    let parity_restarted = RepoStateService::new(RepoStateConfig {
        runtime: rescan.runtime.handle().clone(),
        roots: Arc::new(|_| Ok(Vec::new())),
        settings: Some(rescan.settings.clone()),
        gh: GhConfig {
            program: PathBuf::from("sage-no-such-gh-binary"),
            env_overrides: Vec::new(),
            timeout: Duration::from_secs(5),
        },
        events: Arc::new(|_| {}),
    });
    wait_until("order-parity and cont-order restored", || {
        let linked = parity_restarted.linked_pull_requests();
        linked.contains_key("order-parity") && linked.contains_key("cont-order")
    });
    let restored_order: Vec<u64> = parity_restarted
        .chat_pull_requests("order-parity")
        .into_iter()
        .map(|r| r.number)
        .collect();
    assert_eq!(
        restored_order, live_order,
        "restarted chat_pull_requests must match live order with zero flip across back-to-back calls"
    );
    let cont_restored: Vec<u64> = parity_restarted
        .chat_pull_requests("cont-order")
        .into_iter()
        .map(|r| r.number)
        .collect();
    assert_eq!(
        cont_restored, cont_live,
        "restarted C4 continuation order must match live order with newest PRs first"
    );
}
