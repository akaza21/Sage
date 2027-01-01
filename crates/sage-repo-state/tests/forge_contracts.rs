//! Contracts for the contained `gh` adapter, driven through a real
//! `gh`-shaped executable: this test binary re-runs itself as `gh` when the
//! allowlisted `GH_CONFIG_DIR` holds a `fake-gh.json` script. Real
//! `RepoStateService`, real SQLite, real Git; nothing in Sage is mocked.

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
use sage_workbench_store::{
    PullRequestMergeable, PullRequestRecord, PullRequestReview, PullRequestState, SettingsStore,
};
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
    let contracts: [fn(); 13] = [
        merged_refresh_reaches_every_linked_chat,
        failures_classify_without_overwriting_or_leaking,
        batches_stay_within_four_graphql_calls,
        non_github_remote_starts_no_gh,
        branch_switch_mid_flight_never_leaks_stale_prs,
        multi_root_branch_prs_discover_each_named_branch_and_skip_detached,
        an_older_open_pull_request_of_the_branch_is_found_and_all_are_counted,
        partial_error_preserves_state_and_distinguishes_not_found,
        a_full_registry_drops_its_oldest_links_also_after_a_restart,
        long_descriptions_are_left_out_and_an_answer_too_long_is_an_error,
        links_keep_their_order_when_seen_again_and_after_a_restart,
        overlapping_triggers_dedup_and_branch_lru_reuses_fresh_state,
        gh_config_account_switch_partitions_and_purges_cached_prs,
    ];
    for contract in contracts {
        contract();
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
    let say = |text: &str| {
        let _ = writeln!(std::io::stdout(), "{text}");
    };
    let fail = |text: &str| {
        let _ = writeln!(std::io::stderr(), "{text}");
        1
    };
    match args.first().map(String::as_str) {
        Some("--version") => say("gh version 2.70.0"),
        Some("auth") if script["auth"] == "ok" => {}
        Some("auth") => {
            return fail("You are not logged into any GitHub hosts. To log in, run: gh auth login");
        }
        Some("api") => {
            let mut answer = graphql_answer(&args, &script);
            let repository = &mut answer["data"]["repository"];
            match script["graphql"].as_str() {
                Some("partial") => {
                    answer["errors"] = json!([
                        {"type": "INTERNAL", "message": "temporary failure", "path": ["repository", "p7"]},
                        {"type": "NOT_FOUND", "message": "Could not resolve PR 9", "path": ["repository", "p9"]}
                    ]);
                    say(&answer.to_string());
                    return 1;
                }
                Some("branch_partial") => {
                    repository["branchPulls"] = Value::Null;
                    answer["errors"] = json!([
                        {"type": "INTERNAL", "message": "branch lookup timeout", "path": ["repository", "branchPulls"]}
                    ]);
                    say(&answer.to_string());
                    return 1;
                }
                Some("large") if args.iter().any(|a| a.contains("bodyText")) => {
                    repository["p1"]["bodyText"] = json!("a".repeat(280 * 1024));
                }
                Some("always_huge") => repository["pad"] = json!("x".repeat(280 * 1024)),
                Some("ratelimit") => {
                    return fail("GraphQL: API rate limit exceeded for user ID 1.");
                }
                Some("leak") => {
                    let token = std::env::var("GH_TOKEN").unwrap_or_default();
                    let other = "Other0123456789abcdefXYZ";
                    return fail(&format!(
                        "HTTP 502: token=ghp_{other} url=https://gho_{other}@github.com\tgithub_pat_{other}\n{token}"
                    ));
                }
                _ => {}
            }
            let delay = if let Some(all_ms) = script["all_delay_ms"].as_u64() {
                all_ms
            } else if args.iter().any(|a| a.starts_with("h=")) {
                script["delay_ms"].as_u64().unwrap_or(0)
            } else {
                0
            };
            if delay > 0 {
                std::thread::sleep(Duration::from_millis(delay));
            }
            say(&answer.to_string());
        }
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
        let total = &script["branch_total"];
        let pulls = json!({ "totalCount": total, "nodes": nodes });
        repository.insert("branchPulls".into(), pulls);
        if query.contains("states:[OPEN]") {
            let numbers = script["branch_open"].as_array().into_iter().flatten();
            let open: Vec<Value> = numbers
                .filter_map(Value::as_u64)
                .map(|n| {
                    let mut open = node(&owner, &repo, n, &json!("OPEN"));
                    open["isCrossRepository"] = json!(script["from_fork"] == n);
                    open
                })
                .collect();
            repository.insert("branchOpen".into(), json!({ "nodes": open }));
        }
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
        "additions": 84, "deletions": 19, "changedFiles": 4, "mergeable": "CONFLICTING",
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
}

fn service_with(
    runtime: &tokio::runtime::Runtime,
    settings: &SettingsStore,
    gh: GhConfig,
    roots: HashMap<String, PathBuf>,
) -> RepoStateService {
    RepoStateService::new(RepoStateConfig {
        runtime: runtime.handle().clone(),
        roots: Arc::new(move |id: &str| {
            let root = roots.get(id).map(|path| RootSpec {
                root_id: "r".into(),
                path: path.clone(),
            });
            Ok(root.into_iter().collect())
        }),
        settings: Some(settings.clone()),
        gh,
        events: Arc::new(|_| {}),
    })
}

impl Harness {
    fn new(script: Value) -> Self {
        Self::with(script, std::env::current_exe().unwrap(), HashMap::new())
    }

    fn with(script: Value, program: PathBuf, roots: HashMap<String, PathBuf>) -> Self {
        let dir = TestTempDir::new("repo-state-forge");
        let config_dir = dir.path().join("gh");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::write(config_dir.join(SCRIPT), script.to_string()).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let settings = SettingsStore::open(&dir.path().join("settings.db")).unwrap();
        let gh = GhConfig {
            program,
            env_overrides: vec![
                ("GH_CONFIG_DIR".into(), OsString::from(&config_dir)),
                ("GH_TOKEN".into(), OsString::from(TOKEN)),
            ],
            timeout: Duration::from_secs(10),
        };
        Self {
            service: service_with(&runtime, &settings, gh, roots),
            _dir: dir,
            config_dir,
            runtime,
            settings,
        }
    }

    fn restarted(&self, runtime: &tokio::runtime::Runtime) -> RepoStateService {
        let gh = GhConfig {
            program: PathBuf::from("sage-no-such-gh-binary"),
            ..GhConfig::default()
        };
        service_with(runtime, &self.settings, gh, HashMap::new())
    }

    fn activate(&self, project: &str) {
        let refresh = self
            .service
            .refresh_and_wait(project, RefreshReason::ProjectActivated);
        self.runtime.block_on(refresh);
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

    fn graphql_calls(&self) -> Vec<Vec<String>> {
        let mut calls = self.calls();
        calls.retain(|call| call[0] == "api");
        calls
    }

    fn state(&self, chat: &str) -> Vec<PullRequestState> {
        let linked = self.service.chat_pull_requests(chat);
        linked.iter().map(|p| p.state).collect()
    }

    fn persisted(&self, chat: &str) -> Vec<PullRequestRecord> {
        self.settings.list_chat_pull_requests(chat).unwrap()
    }

    fn all_persisted(&self) -> Vec<(String, u64)> {
        let links = self.settings.load_chat_pull_request_links().unwrap();
        links.into_iter().map(|(c, r)| (c, r.number)).collect()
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

fn urls(numbers: impl IntoIterator<Item = u64>) -> Vec<String> {
    let url = |n| format!("https://github.com/octo/app/pull/{n}");
    numbers.into_iter().map(url).collect()
}

fn numbers(records: &[PullRequestRecord]) -> Vec<u64> {
    records.iter().map(|record| record.number).collect()
}

fn repository(remote: &str) -> PathBuf {
    let root = sage_git::test_fixture::committed_repository("repo-state-forge", "initial");
    sage_git::test_fixture::git(&root, &["remote", "add", "origin", remote]);
    root
}

fn merged_refresh_reaches_every_linked_chat() {
    let h = Harness::new(json!({ "auth": "ok", "prs": { "octo/app#7": "OPEN" } }));
    let url = urls([7]);
    h.service.link_chat_pull_requests("chat-a", &url);
    h.service
        .link_chat_pull_requests("chat-b", &[format!("{}/files#diff", url[0])]);
    wait_until("open", || {
        h.state("chat-a") == [PullRequestState::Open]
            && h.state("chat-b") == [PullRequestState::Open]
    });

    h.script(json!({ "auth": "ok", "prs": { "octo/app#7": "MERGED" } }));
    h.service.refresh_chat_pull_requests("chat-a");
    wait_until("merged everywhere", || {
        h.state("chat-b") == [PullRequestState::Merged]
            && h.persisted("chat-b")[0].state == PullRequestState::Merged
    });
    assert_eq!(h.state("chat-a"), [PullRequestState::Merged]);
    let calls = h.graphql_calls();
    assert_eq!(calls.len(), 2, "one call per refresh: {calls:?}");
}

fn failures_classify_without_overwriting_or_leaking() {
    let h = Harness::new(json!({ "auth": "ok", "prs": { "octo/app#9": "OPEN" } }));
    let url = urls([9]);
    h.service.link_chat_pull_requests("chat", &url);
    wait_until("open", || h.state("chat") == [PullRequestState::Open]);

    for (graphql, expect) in [("leak", "token=[redacted]"), ("ratelimit", "rate")] {
        h.script(json!({ "auth": "ok", "graphql": graphql }));
        h.service.refresh_chat_pull_requests("chat");
        wait_until(graphql, || {
            let error = h.service.chat_pull_requests("chat")[0].last_error.clone();
            error.is_some_and(|e| e.to_ascii_lowercase().contains(expect))
        });
        let record = &h.service.chat_pull_requests("chat")[0];
        assert_eq!(record.state, PullRequestState::Open, "{graphql}");
        for text in [format!("{record:?}"), format!("{:?}", h.persisted("chat"))] {
            for token in ["ghp_", "gho_", "github_pat_"] {
                assert!(!text.contains(token), "{text}");
            }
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

    let signed_out = Harness::new(json!({ "auth": "no" }));
    signed_out.service.link_chat_pull_requests("chat", &url);
    wait_until("signed out", || {
        signed_out.service.forge_status("github.com") == ForgeStatus::NotAuthenticated
    });
    assert!(signed_out.graphql_calls().is_empty());
    assert_eq!(signed_out.state("chat"), [PullRequestState::Unknown]);

    let no_gh = PathBuf::from("sage-no-such-gh-binary");
    let missing = Harness::with(json!({}), no_gh, HashMap::new());
    missing.service.link_chat_pull_requests("chat", &url);
    wait_until("missing", || {
        missing.service.forge_status("github.com") == ForgeStatus::GhMissing
    });
    let error = missing.service.chat_pull_requests("chat")[0]
        .last_error
        .clone();
    assert!(error.is_some_and(|e| e.contains("not installed")));
}

fn batches_stay_within_four_graphql_calls() {
    let mut prs = serde_json::Map::new();
    let mut urls = Vec::new();
    for n in 1..=25_u64 {
        let repo = if n <= 22 { "one" } else { "two" };
        prs.insert(format!("octo/{repo}#{n}"), json!("OPEN"));
        urls.push(format!("https://github.com/octo/{repo}/pull/{n}"));
    }
    let h = Harness::new(json!({ "auth": "ok", "prs": prs }));
    for (index, chunk) in urls.chunks(5).enumerate() {
        h.service
            .link_chat_pull_requests(&format!("chat-{index}"), chunk);
    }
    wait_until("25 open", || {
        (0..5).all(|i| h.state(&format!("chat-{i}")) == [PullRequestState::Open; 5])
    });
    let before = h.graphql_calls().len();
    h.service.refresh_all_pull_requests();
    wait_until("forced refresh", || h.graphql_calls().len() >= before + 3);
    std::thread::sleep(Duration::from_millis(300));
    assert!(h.graphql_calls().len() - before <= 4);

    for call in h.graphql_calls() {
        let query = call.iter().find(|a| a.starts_with("query=")).unwrap();
        assert!(!query.contains("octo"), "the owner is a variable: {query}");
        assert!(call.windows(2).any(|w| w == ["-F", "o=octo"]));
    }
    for hostile in [
        "https://github.com/octo;rm -rf/app/pull/1",
        "https://github.com/$(id)/app/pull/1",
        "https://github.com/octo/app\"){x}/pull/1",
        "https://github.com/octo/app/pull/0",
        "https://gitlab.com/octo/app/pull/1",
    ] {
        assert!(parse_pr_url(hostile).is_none(), "{hostile}");
    }
    assert!(parse_remote_url("git@github.com:octo/app;x.git").is_none());
}

fn non_github_remote_starts_no_gh() {
    let h = Harness::with(
        json!({ "auth": "ok" }),
        std::env::current_exe().unwrap(),
        HashMap::from([("p".into(), repository("git@gitlab.com:octo/app.git"))]),
    );
    h.activate("p");
    h.service.subscribe_branch_pull_requests(Some("p"));
    wait_until("branch target", || h.service.branch_forge("p").is_some());
    assert_eq!(
        h.service.branch_forge("p"),
        Some(("gitlab.com".into(), ForgeStatus::NonGitHubRemote))
    );
    std::thread::sleep(Duration::from_millis(200));
    assert!(h.calls().is_empty());
}

fn branch_switch_mid_flight_never_leaks_stale_prs() {
    let repo = |name: &str| repository(&format!("https://github.com/octo/{name}.git"));
    let h = Harness::with(
        json!({ "auth": "ok", "delay_ms": 600, "branch": { "octo/one": 11, "octo/two": 22 } }),
        std::env::current_exe().unwrap(),
        HashMap::from([("p1".into(), repo("one")), ("p2".into(), repo("two"))]),
    );
    h.activate("p1");
    h.activate("p2");
    let numbers = |project: &str| numbers(&h.service.branch_pull_requests(project));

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
    assert_eq!(
        (
            found.additions,
            found.deletions,
            found.changed_files,
            found.mergeable
        ),
        (
            Some(84),
            Some(19),
            Some(4),
            Some(PullRequestMergeable::Conflicting)
        )
    );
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

fn multi_root_branch_prs_discover_each_named_branch_and_skip_detached() {
    let dir = TestTempDir::new("repo-state-multi-root");
    let cfg = dir.path().join("gh");
    std::fs::create_dir_all(&cfg).unwrap();
    std::fs::write(
        cfg.join(SCRIPT),
        json!({
            "auth": "ok",
            "branch": { "octo/one": 11, "octo/two": 22, "octo/child": 33 }
        })
        .to_string(),
    )
    .unwrap();
    let r1 = repository("https://github.com/octo/one.git");
    sage_git::test_fixture::git(&r1, &["switch", "-q", "-c", "feat/shared"]);
    let r2 = repository("https://github.com/octo/two.git");
    sage_git::test_fixture::git(&r2, &["switch", "-q", "-c", "feat/shared"]);
    let r2_copy = r2.clone();
    let r3 = repository("https://github.com/octo/detached.git");
    sage_git::test_fixture::git(&r3, &["checkout", "-q", "--detach"]);
    let r4_parent = dir.path().join("parent");
    let child_repo = r4_parent.join("svc");
    std::fs::create_dir_all(&child_repo).unwrap();
    sage_git::test_fixture::git(&child_repo, &["init", "-q", "-b", "feat/shared"]);
    sage_git::test_fixture::git(&child_repo, &["config", "user.name", "Test"]);
    sage_git::test_fixture::git(&child_repo, &["config", "user.email", "test@example.com"]);
    sage_git::test_fixture::commit_file(&child_repo, "a.txt", "a\n");
    sage_git::test_fixture::git(
        &child_repo,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/octo/child.git",
        ],
    );

    let rt = tokio::runtime::Runtime::new().unwrap();
    let specs = vec![
        RootSpec {
            root_id: "r1".into(),
            path: r1,
        },
        RootSpec {
            root_id: "r2".into(),
            path: r2,
        },
        RootSpec {
            root_id: "r3".into(),
            path: r3,
        },
        RootSpec {
            root_id: "r4".into(),
            path: r4_parent,
        },
    ];
    let svc = RepoStateService::new(RepoStateConfig {
        runtime: rt.handle().clone(),
        roots: Arc::new(move |id| {
            Ok(if id == "multi" {
                specs.clone()
            } else {
                Vec::new()
            })
        }),
        settings: None,
        gh: GhConfig {
            program: std::env::current_exe().unwrap(),
            env_overrides: vec![("GH_CONFIG_DIR".into(), OsString::from(&cfg))],
            timeout: Duration::from_secs(10),
        },
        events: Arc::new(|_| {}),
    });
    rt.block_on(svc.refresh_and_wait("multi", RefreshReason::ProjectActivated));
    svc.subscribe_branch_pull_requests(Some("multi"));
    wait_until("top-level roots and child repo PRs discovered", || {
        let mut nums = numbers(&svc.branch_pull_requests("multi"));
        nums.sort();
        nums == [11, 22, 33]
    });
    let pr_roots = svc.branch_pull_request_roots("multi");
    assert_eq!(
        pr_roots
            .get("https://github.com/octo/one/pull/11")
            .map(String::as_str),
        Some("r1")
    );
    assert_eq!(
        pr_roots
            .get("https://github.com/octo/two/pull/22")
            .map(String::as_str),
        Some("r2")
    );
    assert!(
        !pr_roots.contains_key("https://github.com/octo/child/pull/33"),
        "child-repo PR sharing a branch name must not map to any top-level root: {pr_roots:?}"
    );
    assert_eq!(svc.pull_requests_snapshot().branch_roots, pr_roots);
    let calls = std::fs::read_to_string(cfg.join(CALLS)).unwrap_or_default();
    assert!(
        !calls.contains("r=detached"),
        "detached HEAD must not query gh: {calls}"
    );
    // Switching r2's branch preserves r1's cached slot without re-querying octo/one.
    let before_one = calls.matches("r=one").count();
    std::fs::write(
        cfg.join(SCRIPT),
        json!({
            "auth": "ok",
            "branch": { "octo/one": 11, "octo/two": 23, "octo/child": 33 }
        })
        .to_string(),
    )
    .unwrap();
    sage_git::test_fixture::git(&r2_copy, &["switch", "-q", "-c", "feat/two"]);
    rt.block_on(svc.refresh_and_wait("multi", RefreshReason::Focus));
    svc.subscribe_branch_pull_requests(Some("multi"));
    wait_until("r2 updated to PR 23 while r1 stays 11", || {
        let mut nums = numbers(&svc.branch_pull_requests("multi"));
        nums.sort();
        nums == [11, 23, 33]
    });
    let calls_after = std::fs::read_to_string(cfg.join(CALLS)).unwrap_or_default();
    assert_eq!(
        calls_after.matches("r=one").count(),
        before_one,
        "unchanged root slot must stay cached without re-querying gh"
    );
}

fn an_older_open_pull_request_of_the_branch_is_found_and_all_are_counted() {
    let root = repository("https://github.com/octo/app.git");
    let script = json!({
        "auth": "ok", "branch": { "octo/app": 30 }, "branch_open": [8, 7], "from_fork": 8, "branch_total": 18,
    });
    let program = std::env::current_exe().unwrap();
    let h = Harness::with(script, program, HashMap::from([("p".into(), root)]));
    h.activate("p");
    h.service.subscribe_branch_pull_requests(Some("p"));
    wait_until("the newest and the older open one", || {
        numbers(&h.service.branch_pull_requests("p")) == [30, 7]
    });
    let totals = h.service.pull_requests_snapshot().branch_totals;
    assert_eq!((totals.len(), totals[0].total), (1, 18));
    assert_eq!((&*totals[0].repo, &*totals[0].branch), ("octo/app", "main"));
}

fn partial_error_preserves_state_and_distinguishes_not_found() {
    let h = Harness::new(json!({
        "auth": "ok",
        "prs": { "octo/app#7": "OPEN", "octo/app#8": "OPEN", "octo/app#9": "OPEN" }
    }));
    h.service.link_chat_pull_requests("chat", &urls([7, 8, 9]));
    wait_until("three open", || {
        h.state("chat") == [PullRequestState::Open; 3]
    });
    h.script(json!({
        "auth": "ok",
        "graphql": "partial",
        "prs": { "octo/app#8": "MERGED" }
    }));
    h.service.refresh_chat_pull_requests("chat");
    let expected = [
        PullRequestState::Open,
        PullRequestState::Merged,
        PullRequestState::NotFound,
    ];
    wait_until("each its own answer", || h.state("chat") == expected);
    assert!(h.service.chat_pull_requests("chat")[0].last_error.is_some());
    wait_until("persisted #7 stays Open", || {
        let mut saved = h.persisted("chat").into_iter();
        let saved = saved.find(|r| r.number == 7).unwrap();
        saved.state == PullRequestState::Open && saved.last_error.is_some()
    });
}

fn a_full_registry_drops_its_oldest_links_also_after_a_restart() {
    let h = Harness::new(json!({ "auth": "no" }));
    let linked =
        |service: &RepoStateService, chat: &str| numbers(&service.chat_pull_requests(chat));
    let kept = |service: &RepoStateService| -> usize {
        service.linked_pull_requests().values().map(Vec::len).sum()
    };
    for i in 0..32 {
        let eight = urls(8 * i + 1..=8 * i + 8);
        assert!(
            h.service
                .link_chat_pull_requests(&format!("chat{i}"), &eight)
        );
    }
    wait_until("256 links saved", || h.all_persisted().len() == 256);
    assert!(h.service.link_chat_pull_requests("new", &urls([257])));
    assert_eq!(linked(&h.service, "new"), [257]);
    assert_eq!(kept(&h.service), 256);
    wait_until("257 links saved", || h.all_persisted().len() == 257);
    let (oldest_chat, oldest) = h.all_persisted()[255].clone();

    let restarted = h.restarted(&h.runtime);
    wait_until("the restored links", || linked(&restarted, "new") == [257]);
    assert!(restarted.link_chat_pull_requests("later", &urls([258])));
    assert_eq!(linked(&restarted, "new"), [257]);
    assert_eq!(linked(&restarted, "later"), [258]);
    assert!(!linked(&restarted, &oldest_chat).contains(&oldest));
    assert!(restarted.link_chat_pull_requests(&oldest_chat, &urls([oldest])));
    wait_until("the link made again is the newest", || {
        h.all_persisted()[0] == (oldest_chat.clone(), oldest)
    });

    let paused = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let starting = h.restarted(&paused);
    assert!(starting.link_chat_pull_requests("before-restore", &urls([999])));
    assert_eq!(kept(&starting), 1);
    paused.block_on(async {
        let restored = async {
            while !starting.linked_pull_requests().contains_key("new") {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(15), restored)
            .await
            .expect("the links are restored");
    });
    assert!(starting.link_chat_pull_requests("after-restore", &urls([1000])));
    assert_eq!(linked(&starting, "before-restore"), [999]);
    assert!(linked(&starting, &oldest_chat).contains(&oldest));
}

fn long_descriptions_are_left_out_and_an_answer_too_long_is_an_error() {
    let h = Harness::new(json!({ "auth": "ok", "prs": { "octo/app#1": "OPEN" } }));
    let first = || h.service.chat_pull_requests("chat").remove(0);
    h.service.link_chat_pull_requests("chat", &urls([1]));
    wait_until("open", || first().state == PullRequestState::Open);
    assert_eq!(
        first().body_preview,
        None,
        "summary-only fetch must omit bodyText"
    );
    assert!(
        h.graphql_calls()
            .iter()
            .all(|call| !call.iter().any(|arg| arg.contains("bodyText"))),
        "summary query must contain 0 bodyText fields: {:?}",
        h.graphql_calls()
    );

    // Explicit detail demand fetches bodyText for the requested PR only.
    let before_body = h.graphql_calls().len();
    h.service
        .ensure_pull_request_body_previews_for_urls(&urls([1]));
    wait_until("body preview loaded", || {
        first().body_preview.as_deref() == Some("body")
    });
    assert_eq!(h.graphql_calls().len(), before_body + 1);
    assert!(
        h.graphql_calls()
            .last()
            .unwrap()
            .iter()
            .any(|arg| arg.contains("bodyText"))
    );
    // Repeated detail demand after preview is populated spawns 0 extra gh calls.
    h.service
        .ensure_pull_request_body_previews_for_urls(&urls([1]));
    std::thread::sleep(Duration::from_millis(120));
    assert_eq!(h.graphql_calls().len(), before_body + 1);

    // Subsequent summary refresh updates state with 0 bodyText while preserving preview.
    let before_summary = h.graphql_calls().len();
    h.script(json!({ "auth": "ok", "prs": { "octo/app#1": "MERGED" } }));
    h.service.refresh_chat_pull_requests("chat");
    wait_until("merged", || first().state == PullRequestState::Merged);
    assert_eq!(first().body_preview.as_deref(), Some("body"));
    assert!(
        !h.graphql_calls()[before_summary..]
            .iter()
            .any(|call| call.iter().any(|arg| arg.contains("bodyText")))
    );

    // Oversized body on explicit detail demand falls back to compact summary cleanly.
    let large = Harness::new(json!({
        "auth": "ok",
        "graphql": "large",
        "prs": { "octo/app#1": "OPEN" }
    }));
    large.service.link_chat_pull_requests("chat", &urls([1]));
    wait_until("large summary open", || {
        large.state("chat") == [PullRequestState::Open]
    });
    let calls_before_large = large.graphql_calls().len();
    large
        .service
        .ensure_pull_request_body_previews_for_urls(&urls([1]));
    wait_until("compact fallback ran", || {
        large.graphql_calls().len() >= calls_before_large + 2
    });
    let large_pr = large.service.chat_pull_requests("chat").remove(0);
    assert_eq!(large_pr.state, PullRequestState::Open);
    assert_eq!(large_pr.body_preview, None);
    assert_eq!(large_pr.last_error, None);

    h.script(json!({ "auth": "ok", "graphql": "always_huge" }));
    h.service.refresh_chat_pull_requests("chat");
    wait_until("the error", || first().last_error.is_some());
    let error = first().last_error.unwrap().to_ascii_lowercase();
    assert!(
        error.contains("limit") || error.contains("truncat"),
        "{error}"
    );
    assert_eq!(first().state, PullRequestState::Merged);
}

fn links_keep_their_order_when_seen_again_and_after_a_restart() {
    let h = Harness::new(json!({ "auth": "no" }));
    let link = |chat: &str, urls: &[String]| h.service.link_chat_pull_requests(chat, urls);
    let ten = urls((1..=10).rev());
    assert!(link("ten", &ten));
    assert!(
        link("ten", &ten),
        "a call adds eight, the next one the rest"
    );
    assert!(!link("ten", &ten));
    assert!(link("few", &urls([3, 2, 1])));
    assert!(link("few", &urls([4])));
    assert!(!link("few", &urls([1, 2, 3])));
    assert!(link("last", &urls([9])));
    wait_until("the last link is saved", || h.persisted("last").len() == 1);

    let restarted = h.restarted(&h.runtime);
    wait_until("the restored links", || {
        restarted.linked_pull_requests().len() == 3
    });
    for (chat, order) in [("ten", (1..=10).rev().collect()), ("few", vec![4, 3, 2, 1])] {
        assert_eq!(numbers(&h.service.chat_pull_requests(chat)), order);
        assert_eq!(numbers(&restarted.chat_pull_requests(chat)), order);
    }
}

fn overlapping_triggers_dedup_and_branch_lru_reuses_fresh_state() {
    let repo = |name: &str| repository(&format!("https://github.com/octo/{name}.git"));
    let mut prs = serde_json::Map::new();
    for n in 1..=8_u64 {
        prs.insert(format!("octo/one#{n}"), json!("OPEN"));
    }
    let h = Harness::with(
        json!({
            "auth": "ok",
            "all_delay_ms": 200,
            "prs": prs,
            "branch": { "octo/one": 11, "octo/two": 22 }
        }),
        std::env::current_exe().unwrap(),
        HashMap::from([("p1".into(), repo("one")), ("p2".into(), repo("two"))]),
    );
    h.activate("p1");
    h.activate("p2");

    // Overlapping chat link + branch subscribe + 100 rapid focus events must coalesce
    // without launching duplicate gh processes for identical in-flight/fresh keys.
    let one_urls: Vec<String> = (1..=8)
        .map(|n| format!("https://github.com/octo/one/pull/{n}"))
        .collect();
    h.service.link_chat_pull_requests("chat-1", &one_urls);
    h.service.subscribe_branch_pull_requests(Some("p1"));
    for _ in 0..100 {
        h.service.window_focused(None);
    }
    wait_until("chat and p1 branch loaded", || {
        h.state("chat-1") == [PullRequestState::Open; 8]
            && numbers(&h.service.branch_pull_requests("p1")) == [11]
    });
    std::thread::sleep(Duration::from_millis(150));
    let calls_after_burst = h.graphql_calls();
    assert!(
        calls_after_burst.len() <= 2,
        "100 focus events + link + branch subscribe must not duplicate gh calls: {calls_after_burst:?}"
    );
    assert!(
        calls_after_burst
            .iter()
            .all(|call| !call.iter().any(|arg| arg.contains("bodyText"))),
        "summary burst must request 0 bodyText bytes"
    );

    // Branch LRU cache: switching p1 -> p2 -> p1 reuses fresh p1 with 0 gh calls.
    h.service.subscribe_branch_pull_requests(Some("p2"));
    wait_until("p2 loaded", || {
        numbers(&h.service.branch_pull_requests("p2")) == [22]
    });
    let calls_before_return = h.graphql_calls().len();
    h.service.subscribe_branch_pull_requests(Some("p1"));
    wait_until("p1 restored from LRU cache", || {
        numbers(&h.service.branch_pull_requests("p1")) == [11]
    });
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(
        h.graphql_calls().len(),
        calls_before_return,
        "returning to a fresh cached branch must launch 0 gh calls"
    );

    // Explicit refresh bypasses branch LRU cache.
    h.service.refresh_branch_pull_requests();
    wait_until("explicit branch refresh ran", || {
        h.graphql_calls().len() == calls_before_return + 1
    });
}

fn gh_config_account_switch_partitions_and_purges_cached_prs() {
    let dir_a = TestTempDir::new("repo-state-acct-a");
    let dir_b = TestTempDir::new("repo-state-acct-b");
    let cfg_a = dir_a.path().join("gh-a");
    let cfg_b = dir_b.path().join("gh-b");
    std::fs::create_dir_all(&cfg_a).unwrap();
    std::fs::create_dir_all(&cfg_b).unwrap();
    std::fs::write(
        cfg_a.join(SCRIPT),
        json!({
            "auth": "ok",
            "prs": { "octo/private#42": "OPEN" },
            "branch": { "octo/private": 11 }
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        cfg_b.join(SCRIPT),
        json!({
            "auth": "ok",
            "prs": {},
            "branch": { "octo/private": 99 }
        })
        .to_string(),
    )
    .unwrap();

    let gh_a = GhConfig {
        program: std::env::current_exe().unwrap(),
        env_overrides: vec![
            ("GH_CONFIG_DIR".into(), OsString::from(&cfg_a)),
            (
                "GH_TOKEN".into(),
                OsString::from("ghp_accountOneSecretToken00001"),
            ),
        ],
        timeout: Duration::from_secs(10),
    };
    let gh_b = GhConfig {
        program: std::env::current_exe().unwrap(),
        env_overrides: vec![
            ("GH_CONFIG_DIR".into(), OsString::from(&cfg_b)),
            (
                "GH_TOKEN".into(),
                OsString::from("ghp_accountTwoSecretToken00002"),
            ),
        ],
        timeout: Duration::from_secs(10),
    };
    assert_ne!(
        gh_a.account_identity_fingerprint("github.com"),
        gh_b.account_identity_fingerprint("github.com")
    );
    // Changing hosts.yml inside the same config dir also changes the fingerprint.
    let gh_hosts = GhConfig {
        program: std::env::current_exe().unwrap(),
        env_overrides: vec![("GH_CONFIG_DIR".into(), OsString::from(&cfg_a))],
        timeout: Duration::from_secs(10),
    };
    std::fs::write(cfg_a.join("hosts.yml"), "github.com:\n  user: alice\n").unwrap();
    let fp_alice = gh_hosts.account_identity_fingerprint("github.com");
    std::fs::write(cfg_a.join("hosts.yml"), "github.com:\n  user: bob\n").unwrap();
    let fp_bob = gh_hosts.account_identity_fingerprint("github.com");
    assert_ne!(fp_alice, fp_bob);

    let root = repository("https://github.com/octo/private.git");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let settings = SettingsStore::open(&dir_a.path().join("settings.db")).unwrap();
    let svc = service_with(
        &runtime,
        &settings,
        gh_a.clone(),
        HashMap::from([("p".into(), root.clone())]),
    );
    runtime.block_on(svc.refresh_and_wait("p", RefreshReason::ProjectActivated));

    let url = vec!["https://github.com/octo/private/pull/42".to_owned()];
    svc.link_chat_pull_requests("chat", &url);
    svc.subscribe_branch_pull_requests(Some("p"));
    wait_until("account A data fetched", || {
        svc.chat_pull_requests("chat")
            .first()
            .is_some_and(|r| r.state == PullRequestState::Open && r.title.is_some())
            && numbers(&svc.branch_pull_requests("p")) == [11]
    });
    svc.ensure_pull_request_body_previews_for_urls(&url);
    wait_until("account A body fetched and persisted", || {
        svc.chat_pull_requests("chat")
            .first()
            .is_some_and(|r| r.body_preview.as_deref() == Some("body"))
            && settings
                .list_chat_pull_requests("chat")
                .unwrap()
                .first()
                .is_some_and(|r| r.body_preview.as_deref() == Some("body"))
    });

    // Live switch to account B: private PR metadata and branch cache from account A
    // must be purged immediately in BOTH RAM and SQLite so nothing leaks across restart.
    svc.set_gh_config(gh_b.clone());
    let purged = svc.chat_pull_requests("chat").remove(0);
    assert_eq!(purged.state, PullRequestState::Unknown);
    assert_eq!(purged.title, None);
    assert_eq!(purged.body_preview, None);
    assert!(svc.branch_pull_requests("p").is_empty());
    let persisted_after_switch = settings.list_chat_pull_requests("chat").unwrap().remove(0);
    assert_eq!(persisted_after_switch.state, PullRequestState::Unknown);
    assert_eq!(persisted_after_switch.title, None);
    assert_eq!(persisted_after_switch.body_preview, None);

    // Restarting under account B before any refresh must NOT reload account A's private PR.
    drop(svc);
    let restarted_b = service_with(
        &runtime,
        &settings,
        gh_b.clone(),
        HashMap::from([("p".into(), root.clone())]),
    );
    wait_until("restarted account B restored placeholder link", || {
        !restarted_b.chat_pull_requests("chat").is_empty()
    });
    let restored_after_live = restarted_b.chat_pull_requests("chat").remove(0);
    assert_eq!(restored_after_live.state, PullRequestState::Unknown);
    assert_eq!(restored_after_live.title, None);
    assert_eq!(restored_after_live.body_preview, None);

    // Refreshing under account B fetches account B's own view (no leak of PR #42 / #11).
    runtime.block_on(restarted_b.refresh_and_wait("p", RefreshReason::ProjectActivated));
    restarted_b.subscribe_branch_pull_requests(Some("p"));
    restarted_b.refresh_all_pull_requests();
    wait_until("account B branch loaded", || {
        numbers(&restarted_b.branch_pull_requests("p")) == [99]
    });
    let after_b = restarted_b.chat_pull_requests("chat").remove(0);
    assert_eq!(after_b.title, None);
    assert_eq!(after_b.body_preview, None);
    drop(restarted_b);

    // Offline account switch: Account A persists private PR #42 and shuts down cleanly,
    // then user switches gh credentials externally and restarts under Account B.
    let offline_settings = SettingsStore::open(&dir_b.path().join("settings-offline.db")).unwrap();
    let svc_a = service_with(
        &runtime,
        &offline_settings,
        gh_a,
        HashMap::from([("p".into(), root.clone())]),
    );
    svc_a.link_chat_pull_requests("chat", &url);
    wait_until("offline test account A persisted", || {
        svc_a
            .chat_pull_requests("chat")
            .first()
            .is_some_and(|r| r.title.is_some())
            && offline_settings
                .list_chat_pull_requests("chat")
                .unwrap()
                .first()
                .is_some_and(|r| r.title.is_some())
    });
    svc_a.ensure_pull_request_body_previews_for_urls(&url);
    wait_until("offline test account A body persisted", || {
        offline_settings
            .list_chat_pull_requests("chat")
            .unwrap()
            .first()
            .is_some_and(|r| r.body_preview.as_deref() == Some("body"))
    });
    drop(svc_a);

    let svc_b = service_with(
        &runtime,
        &offline_settings,
        gh_b,
        HashMap::from([("p".into(), root)]),
    );
    wait_until("offline switch scrubbed persisted PRs on boot", || {
        svc_b
            .chat_pull_requests("chat")
            .first()
            .is_some_and(|r| r.state == PullRequestState::Unknown)
            && offline_settings
                .list_chat_pull_requests("chat")
                .unwrap()
                .first()
                .is_some_and(|r| r.title.is_none() && r.body_preview.is_none())
    });
    let scrubbed = svc_b.chat_pull_requests("chat").remove(0);
    assert_eq!(scrubbed.title, None);
    assert_eq!(scrubbed.body_preview, None);
}
