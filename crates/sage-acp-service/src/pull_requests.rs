use std::{
    collections::BTreeMap,
    io::Read,
    process::{Command, Stdio},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use sage_workbench_store::{ChatPullRequest, PullRequestState};
use serde::Deserialize;

const CACHE_TTL: Duration = Duration::from_secs(60);
const MAX_CACHE_ENTRIES: usize = 256;
const GH_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_STDOUT_BYTES: usize = 32 * 1024;
const MAX_BODY_PREVIEW_BYTES: usize = 512;

type PrCacheMap = BTreeMap<(String, u64), (Instant, ChatPullRequest)>;

static CACHE: OnceLock<Mutex<PrCacheMap>> = OnceLock::new();

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestRef {
    pub repo: String,
    pub number: u64,
    pub url: String,
}

pub fn parse_github_pr_url(raw: &str) -> Option<PullRequestRef> {
    let trimmed = raw
        .trim()
        .trim_end_matches(['.', ',', ')', ']', ';', '"', '\'']);
    let rest = trimmed
        .strip_prefix("https://github.com/")
        .or_else(|| trimmed.strip_prefix("http://github.com/"))?;
    let mut parts = rest.split('/');
    let owner = parts.next()?;
    let repo_name = parts.next()?;
    if parts.next()? != "pull" {
        return None;
    }
    let num_part = parts.next()?.split(['?', '#', '/']).next()?;
    if !is_safe_slug(owner) || !is_safe_slug(repo_name) {
        return None;
    }
    let number: u64 = num_part.parse().ok()?;
    if number == 0 {
        return None;
    }
    let repo = format!("{owner}/{repo_name}");
    let url = format!("https://github.com/{repo}/pull/{number}");
    Some(PullRequestRef { repo, number, url })
}

fn is_safe_slug(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 60
        && !segment.starts_with('-')
        && !segment.starts_with('.')
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub fn resolve_github_pr(pr_ref: &PullRequestRef) -> ChatPullRequest {
    let key = (pr_ref.repo.clone(), pr_ref.number);
    let now = Instant::now();
    let cache = CACHE.get_or_init(|| Mutex::new(BTreeMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some((at, cached)) = guard.get(&key)
        && now.saturating_duration_since(*at) < CACHE_TTL
    {
        return cached.clone();
    }

    let resolved = fetch_via_gh(pr_ref).unwrap_or_else(|| bare_pr(pr_ref));
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= MAX_CACHE_ENTRIES
            && !guard.contains_key(&key)
            && let Some(oldest_key) = guard
                .iter()
                .min_by_key(|(_, (at, _))| *at)
                .map(|(k, _)| k.clone())
        {
            guard.remove(&oldest_key);
        }
        guard.insert(key, (Instant::now(), resolved.clone()));
    }
    resolved
}

fn bare_pr(pr_ref: &PullRequestRef) -> ChatPullRequest {
    ChatPullRequest {
        number: pr_ref.number,
        repo: pr_ref.repo.clone(),
        url: pr_ref.url.clone(),
        title: None,
        state: PullRequestState::Unknown,
        head_ref: None,
        base_ref: None,
        author: None,
        body_preview: None,
        fetched_at_ms: None,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhPrView {
    number: u64,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    is_draft: bool,
    #[serde(default)]
    head_ref_name: Option<String>,
    #[serde(default)]
    base_ref_name: Option<String>,
    #[serde(default)]
    author: Option<GhAuthor>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    url: Option<String>,
}

#[derive(Deserialize)]
struct GhAuthor {
    #[serde(default)]
    login: Option<String>,
}

fn fetch_via_gh(pr_ref: &PullRequestRef) -> Option<ChatPullRequest> {
    let mut cmd = Command::new("gh");
    cmd.args([
        "pr",
        "view",
        &pr_ref.number.to_string(),
        "--repo",
        &pr_ref.repo,
        "--json",
        "number,title,state,isDraft,headRefName,baseRefName,author,body,url",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::with_capacity(4096);
        let mut limited = (&mut stdout).take(MAX_STDOUT_BYTES as u64);
        let _ = limited.read_to_end(&mut buf);
        let _ = std::io::copy(&mut stdout, &mut std::io::sink());
        buf
    });
    let deadline = Instant::now() + GH_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let bytes = reader.join().ok()?;
    if !status.is_some_and(|s| s.success()) {
        return None;
    }
    let parsed: GhPrView = serde_json::from_slice(&bytes).ok()?;
    let state = if parsed.is_draft {
        PullRequestState::Draft
    } else {
        match parsed
            .state
            .as_deref()
            .map(|s| s.to_ascii_uppercase())
            .as_deref()
        {
            Some("OPEN") => PullRequestState::Open,
            Some("MERGED") => PullRequestState::Merged,
            Some("CLOSED") => PullRequestState::Closed,
            _ => PullRequestState::Unknown,
        }
    };
    let body_preview = parsed
        .body
        .as_deref()
        .map(compact_body_preview)
        .filter(|s| !s.is_empty());
    let fetched_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .ok();
    Some(ChatPullRequest {
        number: if parsed.number > 0 {
            parsed.number
        } else {
            pr_ref.number
        },
        repo: pr_ref.repo.clone(),
        url: parsed
            .url
            .filter(|u| !u.trim().is_empty())
            .unwrap_or_else(|| pr_ref.url.clone()),
        title: parsed
            .title
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty()),
        state,
        head_ref: parsed.head_ref_name.filter(|s| !s.trim().is_empty()),
        base_ref: parsed.base_ref_name.filter(|s| !s.trim().is_empty()),
        author: parsed
            .author
            .and_then(|a| a.login)
            .filter(|s| !s.trim().is_empty()),
        body_preview,
        fetched_at_ms,
    })
}

fn compact_body_preview(raw: &str) -> String {
    let mut out = String::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("<!--") {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(trimmed);
        if out.len() >= MAX_BODY_PREVIEW_BYTES {
            break;
        }
    }
    if out.len() <= MAX_BODY_PREVIEW_BYTES {
        return out;
    }
    let mut end = MAX_BODY_PREVIEW_BYTES;
    while end > 0 && !out.is_char_boundary(end) {
        end -= 1;
    }
    out[..end].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_rejects_github_pull_request_urls() {
        let parsed =
            parse_github_pr_url("https://github.com/org/sage/pull/687/files?w=1.").unwrap();
        assert_eq!(parsed.repo, "org/sage");
        assert_eq!(parsed.number, 687);
        assert_eq!(parsed.url, "https://github.com/org/sage/pull/687");

        assert!(parse_github_pr_url("https://github.com/-bad/sage/pull/1").is_none());
        assert!(parse_github_pr_url("https://github.com/org/sage/issues/1").is_none());
        assert!(parse_github_pr_url("https://example.com/org/sage/pull/1").is_none());
    }
}
