//! One batched `gh api graphql` call per repository: up to [`MAX_ALIASES`]
//! pull requests by number plus, while a surface subscribes, the current
//! branch's pull requests. `owner`/`repo` travel only as GraphQL variables;
//! the only interpolated values are validated `u64` numbers.

use std::ffi::OsString;

use sage_core::text::truncate_utf8;
use sage_workbench_store::{
    PullRequestChecks, PullRequestMergeable, PullRequestRecord, PullRequestReview, PullRequestState,
};
use serde_json::Value;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{
    classify::{ForgeError, classify_failure},
    gh_process::{GhConfig, run_gh},
    url::{GITHUB_HOST, PrKey, is_valid_host, is_valid_slug},
};

pub(crate) const MAX_ALIASES: usize = 20;
const MAX_OPEN: usize = 12;
const MAX_BRANCH_BYTES: usize = 255;
const MAX_BODY_PREVIEW_BYTES: usize = 512;
const BRANCH_ALIAS: &str = "branchPulls";
const OPEN_ALIAS: &str = "branchOpen";
const FIELDS_WITH_BODY: &str = "fragment F on PullRequest{number title state isDraft mergedAt closedAt \
updatedAt url headRefName baseRefName author{login} reviewDecision additions deletions changedFiles \
mergeable commits(last:1){nodes{commit{statusCheckRollup{contexts{\
checkRunCountsByState{state count} statusContextCountsByState{state count}}}}}} bodyText}";
const FIELDS_META: &str = "fragment F on PullRequest{number title state isDraft mergedAt closedAt \
updatedAt url headRefName baseRefName author{login} reviewDecision additions deletions changedFiles \
mergeable commits(last:1){nodes{commit{\
statusCheckRollup{contexts{checkRunCountsByState{state count} \
statusContextCountsByState{state count}}}}}}}";

/// Which GraphQL fragment fields a batch requests.
/// `Summary` omits `bodyText` completely (0 body bytes); `BodyPreview` is used
/// only on explicit detail demand (Surface Peek).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub(crate) enum PrFieldSet {
    #[default]
    Summary,
    BodyPreview,
}

/// One repository's refresh window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BatchRequest {
    pub host: String,
    pub owner: String,
    pub repo: String,
    pub account_identity: u64,
    pub numbers: Vec<u64>,
    pub branch: Option<String>,
    pub fields: PrFieldSet,
}

/// Per-PR GraphQL alias result: confirmed state, confirmed `NOT_FOUND`, or transient failure.
#[derive(Debug)]
pub(crate) enum PrFetch {
    Found(Box<PullRequestRecord>),
    NotFound,
    Transient(String),
}

/// Branch query result inside a batch.
#[derive(Debug, Default)]
pub(crate) enum BranchFetch {
    #[default]
    Omitted,
    Ok {
        records: Vec<PullRequestRecord>,
        total: usize,
    },
    Failed,
}

#[derive(Debug, Default)]
pub(crate) struct BatchOutcome {
    pub prs: Vec<(u64, PrFetch)>,
    pub branch: BranchFetch,
    pub compact_fallback: bool,
}

impl BatchRequest {
    /// The `gh` argv, or `None` when nothing valid is left to ask for.
    pub(crate) fn args(&self) -> Option<Vec<OsString>> {
        if !is_valid_host(&self.host) || !is_valid_slug(&self.owner) || !is_valid_slug(&self.repo) {
            return None;
        }
        let branch = self
            .branch
            .as_deref()
            .filter(|b| !b.is_empty() && b.len() <= MAX_BRANCH_BYTES && !b.contains('\0'));
        let numbers: Vec<u64> = self
            .numbers
            .iter()
            .copied()
            .filter(|n| *n > 0)
            .take(MAX_ALIASES)
            .collect();
        if numbers.is_empty() && branch.is_none() {
            return None;
        }
        let mut selections = String::new();
        for number in &numbers {
            selections.push_str(&format!("p{number}:pullRequest(number:{number}){{...F}} "));
        }
        let mut params = String::from("$o:String!,$r:String!");
        if branch.is_some() {
            params.push_str(",$h:String!");
            selections.push_str(&format!(
                "{BRANCH_ALIAS}:pullRequests(headRefName:$h,first:3,\
                 orderBy:{{field:UPDATED_AT,direction:DESC}}){{totalCount nodes{{...F}}}} \
                 {OPEN_ALIAS}:pullRequests(headRefName:$h,states:[OPEN],first:{MAX_OPEN},\
                 orderBy:{{field:UPDATED_AT,direction:DESC}}){{nodes{{isCrossRepository ...F}}}}"
            ));
        }
        let fields = match self.fields {
            PrFieldSet::Summary => FIELDS_META,
            PrFieldSet::BodyPreview => FIELDS_WITH_BODY,
        };
        let query =
            format!("query({params}){{repository(owner:$o,name:$r){{{selections}}}}} {fields}");
        let mut args: Vec<OsString> = vec!["api".into(), "graphql".into()];
        if self.host != GITHUB_HOST {
            args.extend(["--hostname".into(), self.host.clone().into()]);
        }
        args.extend(["-f".into(), format!("query={query}").into()]);
        args.extend([
            variable_flag(&self.owner).into(),
            format!("o={}", self.owner).into(),
        ]);
        args.extend([
            variable_flag(&self.repo).into(),
            format!("r={}", self.repo).into(),
        ]);
        if let Some(branch) = branch {
            // Raw `-f`: no `@file`, number or `{placeholder}` handling for a branch name.
            args.extend(["-f".into(), format!("h={branch}").into()]);
        }
        Some(args)
    }

    /// Runs one GraphQL batch; retries once without `bodyText` if stdout hit the cap.
    pub(crate) async fn run(
        &self,
        gh: &GhConfig,
        now: i64,
    ) -> Option<Result<BatchOutcome, ForgeError>> {
        let args = self.args()?;
        let mut output = match run_gh(gh, &args).await {
            Ok(out) => out,
            Err(err) => return Some(Err(err)),
        };
        let mut compact_fallback = false;
        if output.stdout_truncated && self.fields == PrFieldSet::BodyPreview {
            let mut compact = self.clone();
            compact.fields = PrFieldSet::Summary;
            if let Some(compact_args) = compact.args() {
                compact_fallback = true;
                output = match run_gh(gh, &compact_args).await {
                    Ok(out) => out,
                    Err(err) => return Some(Err(err)),
                };
            }
        }
        if output.stdout_truncated {
            return Some(Err(ForgeError::Unknown(
                "GitHub response exceeded 256 KiB output limit".into(),
            )));
        }
        Some(match parse_batch(self, &output.stdout, now) {
            Ok(mut outcome) => {
                outcome.compact_fallback = compact_fallback;
                Ok(outcome)
            }
            Err(_) if !output.success => Err(classify_failure(&output.stderr)),
            Err(error) => Err(error),
        })
    }

    fn key(&self, number: u64) -> PrKey {
        PrKey {
            host: self.host.clone(),
            owner: self.owner.clone(),
            repo: self.repo.clone(),
            number,
        }
    }
}

/// `-F` for validated slugs; `-f` for the few slugs `gh -F` would retype
/// (an all-digit name, `true`, `false`, `null`) so they stay GraphQL strings.
fn variable_flag(value: &str) -> &'static str {
    let retyped = value.parse::<i64>().is_ok() || matches!(value, "true" | "false" | "null");
    if retyped { "-f" } else { "-F" }
}

/// Parses `gh`'s stdout. `gh` exits non-zero when GraphQL returns errors but
/// still prints the document, so this runs on failure too.
pub(crate) fn parse_batch(
    request: &BatchRequest,
    stdout: &[u8],
    now_ms: i64,
) -> Result<BatchOutcome, ForgeError> {
    let document: Value = serde_json::from_slice(stdout)
        .map_err(|_| ForgeError::Unknown("unreadable GitHub response".into()))?;
    let error_types: Vec<&str> = document["errors"]
        .as_array()
        .map(|errors| errors.iter().filter_map(|e| e["type"].as_str()).collect())
        .unwrap_or_default();
    if error_types.contains(&"RATE_LIMITED") {
        return Err(ForgeError::RateLimited { reset_at_ms: None });
    }
    let repository = &document["data"]["repository"];
    let mut outcome = BatchOutcome::default();
    if repository.is_null() {
        let confirmed_missing = error_types.contains(&"NOT_FOUND")
            && error_types.iter().all(|kind| *kind == "NOT_FOUND");
        if !confirmed_missing {
            return Err(ForgeError::Unknown("GitHub returned no repository".into()));
        }
        outcome.prs = request
            .numbers
            .iter()
            .take(MAX_ALIASES)
            .map(|n| (*n, PrFetch::NotFound))
            .collect();
        if request.branch.is_some() {
            outcome.branch = BranchFetch::Ok {
                records: Vec::new(),
                total: 0,
            };
        }
        return Ok(outcome);
    }
    for number in request.numbers.iter().take(MAX_ALIASES) {
        let alias = format!("p{number}");
        let node = &repository[&alias];
        let fetch = if !node.is_null() {
            PrFetch::Found(Box::new(record(request.key(*number), node, now_ms)))
        } else {
            match alias_error(&document, &alias) {
                Some((Some("NOT_FOUND"), _)) => PrFetch::NotFound,
                Some((_, Some(msg))) if !msg.trim().is_empty() => {
                    PrFetch::Transient(msg.trim().to_owned())
                }
                _ => PrFetch::Transient("GitHub returned incomplete PR data".into()),
            }
        };
        outcome.prs.push((*number, fetch));
    }
    if request.branch.is_some() {
        outcome.branch = match repository[BRANCH_ALIAS]["nodes"].as_array() {
            Some(nodes) => {
                let open = repository[OPEN_ALIAS]["nodes"].as_array();
                let open = open.into_iter().flatten().take(MAX_OPEN);
                let open = open.filter(|node| node["isCrossRepository"] != true);
                let mut records: Vec<PullRequestRecord> = Vec::new();
                for node in nodes.iter().take(3).chain(open) {
                    if let Some(number) = node["number"].as_u64().filter(|n| *n > 0)
                        && !records.iter().any(|known| known.number == number)
                    {
                        records.push(record(request.key(number), node, now_ms));
                    }
                }
                let total = repository[BRANCH_ALIAS]["totalCount"].as_u64();
                let total = total.map_or(0, |total| total as usize).max(records.len());
                BranchFetch::Ok { records, total }
            }
            None => BranchFetch::Failed,
        };
    }
    Ok(outcome)
}

fn alias_error<'a>(document: &'a Value, alias: &str) -> Option<(Option<&'a str>, Option<&'a str>)> {
    document["errors"].as_array()?.iter().find_map(|error| {
        let path = error["path"].as_array()?;
        let matches = path.len() >= 2
            && path[0].as_str() == Some("repository")
            && path[1].as_str() == Some(alias);
        matches.then(|| (error["type"].as_str(), error["message"].as_str()))
    })
}

fn record(key: PrKey, node: &Value, now_ms: i64) -> PullRequestRecord {
    let text = |field: &str| {
        node[field]
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    };
    let state = match (node["state"].as_str(), node["isDraft"].as_bool()) {
        (Some("OPEN"), Some(true)) => PullRequestState::Draft,
        (Some("OPEN"), _) => PullRequestState::Open,
        (Some("MERGED"), _) => PullRequestState::Merged,
        (Some("CLOSED"), _) => PullRequestState::Closed,
        _ => PullRequestState::Unknown,
    };
    let url = text("url")
        .filter(|u| u.starts_with(&format!("https://{}/", key.host)))
        .unwrap_or_else(|| key.url());
    PullRequestRecord {
        host: key.host.clone(),
        repo: key.repo_slug(),
        number: key.number,
        url,
        title: text("title"),
        state,
        head_ref: text("headRefName"),
        base_ref: text("baseRefName"),
        author: node["author"]["login"].as_str().map(str::to_owned),
        body_preview: node["bodyText"]
            .as_str()
            .map(compact_body_preview)
            .filter(|b| !b.is_empty()),
        merged_at_ms: timestamp_ms(&node["mergedAt"]),
        closed_at_ms: timestamp_ms(&node["closedAt"]),
        updated_at_ms: timestamp_ms(&node["updatedAt"]),
        last_error: None,
        fetched_at_ms: Some(now_ms),
        checks: checks(&node["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["contexts"]),
        review: match node["reviewDecision"].as_str() {
            Some("APPROVED") => Some(PullRequestReview::Approved),
            Some("CHANGES_REQUESTED") => Some(PullRequestReview::ChangesRequested),
            Some("REVIEW_REQUIRED") => Some(PullRequestReview::Required),
            _ => None,
        },
        additions: node["additions"].as_u64(),
        deletions: node["deletions"].as_u64(),
        changed_files: node["changedFiles"].as_u64(),
        mergeable: match node["mergeable"].as_str() {
            Some("MERGEABLE") => Some(PullRequestMergeable::Mergeable),
            Some("CONFLICTING") => Some(PullRequestMergeable::Conflicting),
            Some("UNKNOWN") => Some(PullRequestMergeable::Unknown),
            _ => None,
        },
    }
}

fn checks(contexts: &Value) -> Option<PullRequestChecks> {
    let mut checks = PullRequestChecks::default();
    for field in ["checkRunCountsByState", "statusContextCountsByState"] {
        for counted in contexts[field].as_array().into_iter().flatten() {
            let count = counted["count"].as_u64().unwrap_or(0) as u32;
            let sum = match counted["state"].as_str() {
                Some("SUCCESS" | "NEUTRAL" | "SKIPPED") => &mut checks.passed,
                Some(
                    "ACTION_REQUIRED" | "CANCELLED" | "ERROR" | "FAILURE" | "STALE"
                    | "STARTUP_FAILURE" | "TIMED_OUT",
                ) => &mut checks.failed,
                _ => &mut checks.running,
            };
            *sum = sum.saturating_add(count);
        }
    }
    (checks != PullRequestChecks::default()).then_some(checks)
}

fn timestamp_ms(value: &Value) -> Option<i64> {
    let parsed = OffsetDateTime::parse(value.as_str()?, &Rfc3339).ok()?;
    i64::try_from(parsed.unix_timestamp_nanos() / 1_000_000).ok()
}

fn compact_body_preview(raw: &str) -> String {
    let mut out = String::new();
    for line in raw.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line);
        if out.len() >= MAX_BODY_PREVIEW_BYTES {
            break;
        }
    }
    truncate_utf8(&mut out, MAX_BODY_PREVIEW_BYTES);
    out
}
