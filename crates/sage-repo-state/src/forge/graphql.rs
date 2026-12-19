//! One batched `gh api graphql` call per repository: up to [`MAX_ALIASES`]
//! pull requests by number plus, while a surface subscribes, the current
//! branch's pull requests. `owner`/`repo` travel only as GraphQL variables;
//! the only interpolated values are validated `u64` numbers.

use std::ffi::OsString;

use sage_workbench_store::{PullRequestRecord, PullRequestState};
use serde_json::Value;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{
    classify::ForgeError,
    url::{GITHUB_HOST, PrKey, is_valid_host, is_valid_slug},
};

pub(crate) const MAX_ALIASES: usize = 20;
const MAX_BRANCH_BYTES: usize = 255;
const MAX_BODY_PREVIEW_BYTES: usize = 512;
const BRANCH_ALIAS: &str = "branchPulls";
const FIELDS: &str = "fragment F on PullRequest{number title state isDraft mergedAt closedAt \
updatedAt url headRefName baseRefName author{login} bodyText}";

/// One repository's refresh window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BatchRequest {
    pub host: String,
    pub owner: String,
    pub repo: String,
    pub numbers: Vec<u64>,
    pub branch: Option<String>,
}

/// Per number: the fetched record, or `None` when GitHub reports no such pull request.
#[derive(Debug, Default)]
pub(crate) struct BatchOutcome {
    pub prs: Vec<(u64, Option<PullRequestRecord>)>,
    pub branch: Vec<PullRequestRecord>,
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
                 orderBy:{{field:UPDATED_AT,direction:DESC}}){{nodes{{...F}}}}"
            ));
        }
        let query =
            format!("query({params}){{repository(owner:$o,name:$r){{{selections}}}}} {FIELDS}");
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
        if !error_types.contains(&"NOT_FOUND") {
            return Err(ForgeError::Unknown("GitHub returned no repository".into()));
        }
        outcome.prs = request.numbers.iter().map(|n| (*n, None)).collect();
        return Ok(outcome);
    }
    for number in request.numbers.iter().take(MAX_ALIASES) {
        let node = &repository[format!("p{number}")];
        let record = (!node.is_null()).then(|| record(request.key(*number), node, now_ms));
        outcome.prs.push((*number, record));
    }
    if let Some(nodes) = repository[BRANCH_ALIAS]["nodes"].as_array() {
        for node in nodes.iter().take(3) {
            if let Some(number) = node["number"].as_u64().filter(|n| *n > 0) {
                outcome
                    .branch
                    .push(record(request.key(number), node, now_ms));
            }
        }
    }
    Ok(outcome)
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
    }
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
    let mut end = out.len().min(MAX_BODY_PREVIEW_BYTES);
    while !out.is_char_boundary(end) {
        end -= 1;
    }
    out.truncate(end);
    out
}
