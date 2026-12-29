//! Pure model behind Overview's Source Control section.

use std::collections::{HashMap, HashSet};

use gpui::Hsla;
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::time::now_millis;
use sage_domain::{repository::RootRepositoryStatus, resource::ResourceRef};
use sage_git::{CHILD_REPOSITORY_STATE, parse_child_root_id};
use sage_repo_state::{BranchPullRequestTotal, ForgeStatus};
use sage_workbench_store::{PullRequestRecord, PullRequestState};
use url::Url;

use crate::editor::rail_git_tree::{format_capped_count, is_root_truncated};
use crate::runtime::MAX_GIT_CHANGES;
use crate::state::{GitStatusTone, WorkbenchState, git_status_badge};
use crate::theme::SagePalette;

const MAX_PR_ROWS: usize = 3;
const MAX_OPEN_PR_ROWS: usize = 12;
const MAX_PREVIEW_CHANGES: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverviewChangedFile {
    pub resource: ResourceRef,
    pub display_path: String,
    pub badge: &'static str,
    pub tone: GitStatusTone,
    pub is_deleted: bool,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverviewRepoLine {
    pub root_id: String,
    pub folder: Option<String>,
    pub branch: String,
    pub is_detached: bool,
    pub is_child_repo: bool,
    pub upstream: Option<String>,
    pub ahead: u64,
    pub behind: u64,
    pub changed_count: usize,
    pub dirty_label: Option<String>,
    pub additions: u64,
    pub deletions: u64,
    pub has_line_stats: bool,
    pub counts_partial: bool,
    pub changes: Vec<OverviewChangedFile>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OverviewPrLine {
    pub record: PullRequestRecord,
    pub can_view_files: bool,
    pub repo_label: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UnlistedPullRequests {
    pub count: usize,
    pub repo: String,
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct OverviewGitModel {
    pub project_id: Option<String>,
    pub repos: Vec<OverviewRepoLine>,
    pub has_top_level_repo: bool,
    pub is_checking: bool,
    pub is_finding_prs: bool,
    pub scope_message: Option<String>,
    pub prs: Vec<OverviewPrLine>,
    pub hidden_prs: Vec<OverviewPrLine>,
    pub unlisted_prs: Vec<UnlistedPullRequests>,
    pub forge_hint: Option<String>,
}

pub fn pr_state_look(
    state: PullRequestState,
    palette: &SagePalette,
) -> (&'static str, AssetIcon, Hsla) {
    use PullRequestState as State;
    match state {
        State::Open => ("Open", AssetIcon::GitPullRequest, palette.success),
        State::Draft => ("Draft", AssetIcon::GitPullRequestDraft, palette.text_dim),
        State::Merged => ("Merged", AssetIcon::GitMerge, palette.pr_merged),
        State::Closed => ("Closed", AssetIcon::GitPullRequestClosed, palette.danger),
        State::NotFound => ("Not found", AssetIcon::CircleAlert, palette.text_muted),
        State::Unknown => (
            "Status unavailable",
            AssetIcon::CircleAlert,
            palette.text_muted,
        ),
    }
}

pub fn forge_hint(status: &ForgeStatus, shows_any: bool, now_ms: i64) -> Option<String> {
    let hint = match status {
        ForgeStatus::Ready | ForgeStatus::Unknown => return None,
        ForgeStatus::GhMissing => "Install GitHub CLI (gh) to see pull request status",
        ForgeStatus::NotAuthenticated => "Run `gh auth login` to see pull request status",
        ForgeStatus::RateLimited { reset_at_ms } => {
            let min = ((reset_at_ms - now_ms).max(0) + 59_999) / 60_000;
            return Some(format!("GitHub rate limit reached · retrying in {min} min"));
        }
        ForgeStatus::Offline if !shows_any => "GitHub is unreachable",
        ForgeStatus::Offline => "GitHub is unreachable · showing last known status",
        ForgeStatus::NonGitHubRemote => "Pull request status works for GitHub remotes",
    };
    Some(hint.to_owned())
}

fn repo_line(root: &RootRepositoryStatus, snap: &WorkbenchState) -> OverviewRepoLine {
    let is_child_repo = root.state == CHILD_REPOSITORY_STATE;
    let child = is_child_repo
        .then(|| parse_child_root_id(&root.root_id).map(|(_, c)| c))
        .flatten();
    let folder = child
        .map(str::to_owned)
        .or_else(|| snap.root_display_name(&root.root_id).map(str::to_owned));
    let (branch, is_detached) = match root.branch.as_deref() {
        None | Some("HEAD (detached)") => ("detached HEAD".into(), true),
        Some(s) => match s.strip_suffix(" (detached)") {
            Some(oid) if !oid.is_empty() => (format!("detached @ {oid}"), true),
            Some(_) => ("detached HEAD".into(), true),
            None => (s.to_owned(), false),
        },
    };
    let dirty = root.changes.len();
    let truncated = snap.repositories.truncated || is_root_truncated(root);
    let (mut additions, mut deletions, mut has_line_stats, mut counts_partial) =
        (0_u64, 0_u64, false, truncated);
    for c in &root.changes {
        if c.additions.is_some() || c.deletions.is_some() {
            has_line_stats = true;
            additions = additions.saturating_add(c.additions.unwrap_or(0));
            deletions = deletions.saturating_add(c.deletions.unwrap_or(0));
        } else {
            counts_partial = true;
        }
    }
    let prefix = child.map(|c| format!("{c}/"));
    let changes = root
        .changes
        .iter()
        .take(MAX_PREVIEW_CHANGES)
        .map(|c| {
            let (badge, tone) = git_status_badge(&c.worktree_status, &c.index_status);
            let rel = &c.resource.relative_path;
            let display_path = prefix
                .as_deref()
                .and_then(|p| rel.strip_prefix(p))
                .unwrap_or(rel)
                .to_owned();
            OverviewChangedFile {
                resource: c.resource.clone(),
                display_path,
                badge,
                tone,
                is_deleted: badge == "D",
                additions: c.additions,
                deletions: c.deletions,
            }
        })
        .collect();
    OverviewRepoLine {
        root_id: root.root_id.clone(),
        folder,
        branch,
        is_detached,
        is_child_repo,
        upstream: root.upstream.clone(),
        ahead: root.ahead,
        behind: root.behind,
        changed_count: dirty,
        dirty_label: (dirty > 0 || truncated)
            .then(|| format_capped_count(dirty, MAX_GIT_CHANGES, truncated)),
        additions,
        deletions,
        has_line_stats,
        counts_partial,
        changes,
    }
}

pub(crate) fn overview_git_model_for(snap: &WorkbenchState) -> OverviewGitModel {
    let chat_prs = snap
        .active_chat_id
        .as_deref()
        .and_then(|cid| snap.chat_pull_requests.get(cid))
        .map_or(&[][..], Vec::as_slice);
    let (host_id, is_private) = (snap.active_host_id(), snap.is_active_project_private());
    let project = snap
        .active_project
        .as_ref()
        .map(|p| p.id.as_str())
        .filter(|_| !is_private);
    let branch_prs = project.map_or_else(Vec::new, |pid| {
        snap.runtime.branch_pull_requests(host_id, pid)
    });
    let pr_roots = project.map_or_else(HashMap::new, |pid| {
        snap.runtime.branch_pull_request_roots(host_id, pid)
    });
    let is_finding_prs =
        project.is_some_and(|pid| snap.runtime.is_finding_branch_pull_requests(host_id, pid));
    let forge = project
        .and_then(|pid| snap.runtime.branch_forge(host_id, pid))
        .map(|(_, status)| status)
        .or_else(|| {
            chat_prs
                .first()
                .map(|pr| snap.runtime.forge_status(host_id, &pr.host))
        });
    let roots = &snap.repositories.roots;
    let repos: Vec<_> = roots
        .iter()
        .filter(|r| r.state == "repository")
        .chain(
            snap.repositories
                .child_repos
                .iter()
                .filter(|r| r.state == CHILD_REPOSITORY_STATE),
        )
        .map(|r| repo_line(r, snap))
        .collect();
    let has_top_level_repo = repos.iter().any(|r| !r.is_child_repo);
    let unavailable = roots.iter().find(|r| r.state == "unavailable");
    let root_msg = roots
        .iter()
        .find_map(|r| r.message.as_deref().filter(|m| !m.is_empty()));
    let is_checking = project.is_some() && roots.is_empty() && snap.is_git_auto_refreshing();
    let scope_message = (repos.is_empty() && !is_checking).then(|| match unavailable {
        Some(r) => match r.message.as_deref() {
            None | Some("") => "Git status unavailable for this project".into(),
            Some(m) => format!("Git status unavailable: {m}"),
        },
        None if root_msg.is_some() => root_msg.unwrap_or_default().to_owned(),
        None if project.is_none() && roots.is_empty() => "No project chosen".into(),
        None if snap.lacks_git_status() => "Could not check Git status".into(),
        None if roots.is_empty() => "This project has no folder".into(),
        None => "No Git repository in this project".into(),
    });
    let mut all_prs: Vec<&PullRequestRecord> = Vec::new();
    for pr in chat_prs.iter().chain(&branch_prs) {
        if !all_prs.iter().any(|existing| existing.url == pr.url) {
            all_prs.push(pr);
        }
    }
    all_prs.sort_by_key(|pr| !is_open_pr(pr.state));
    let open_count = all_prs.iter().filter(|pr| is_open_pr(pr.state)).count();
    let visible = MAX_PR_ROWS.max(open_count.min(MAX_OPEN_PR_ROWS));
    let totals = project.map_or_else(Vec::new, |pid| {
        snap.runtime.branch_pull_request_totals(host_id, pid)
    });
    let unlisted_prs = totals
        .iter()
        .filter_map(|branch| unlisted_pull_requests(branch, &all_prs))
        .collect();
    let mut prs: Vec<OverviewPrLine> = all_prs
        .into_iter()
        .map(|pr| OverviewPrLine {
            can_view_files: can_view_pr_files(pr, &pr_roots, roots),
            record: pr.clone(),
            repo_label: None,
        })
        .collect();
    let labels = pr_repo_labels(&prs, &pr_roots, snap);
    for (line, label) in prs.iter_mut().zip(labels) {
        line.repo_label = label;
    }
    let hidden_prs = prs.split_off(visible.min(prs.len()));
    let forge_hint = forge
        .as_ref()
        .and_then(|s| forge_hint(s, !prs.is_empty(), now_millis()));
    OverviewGitModel {
        project_id: project.map(str::to_owned),
        repos,
        has_top_level_repo,
        is_checking,
        is_finding_prs,
        scope_message,
        prs,
        hidden_prs,
        unlisted_prs,
        forge_hint,
    }
}

fn unlisted_pull_requests(
    branch: &BranchPullRequestTotal,
    known: &[&PullRequestRecord],
) -> Option<UnlistedPullRequests> {
    let of_branch = known.iter().filter(|pr| {
        pr.host == branch.host
            && pr.repo.eq_ignore_ascii_case(&branch.repo)
            && pr.head_ref.as_deref() == Some(&*branch.branch)
    });
    let count = branch.total.saturating_sub(of_branch.count());
    let list = format!("https://{}/{}/pulls", branch.host, branch.repo);
    let query = format!("is:pr head:{}", branch.branch);
    let url = Url::parse_with_params(&list, [("q", query)]).ok()?;
    (count > 0).then(|| UnlistedPullRequests {
        count,
        repo: branch.repo.clone(),
        url: url.into(),
    })
}

fn is_open_pr(state: PullRequestState) -> bool {
    matches!(state, PullRequestState::Open | PullRequestState::Draft)
}

fn pr_repo_labels(
    prs: &[OverviewPrLine],
    pr_roots: &HashMap<String, String>,
    snap: &WorkbenchState,
) -> Vec<Option<String>> {
    let distinct: HashSet<(&str, &str)> = prs
        .iter()
        .map(|p| (p.record.host.as_str(), p.record.repo.as_str()))
        .collect();
    if distinct.len() <= 1 {
        return vec![None; prs.len()];
    }
    let raw: Vec<String> = prs
        .iter()
        .map(|p| {
            pr_roots
                .get(&p.record.url)
                .and_then(|rid| snap.root_display_name(rid))
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    p.record
                        .repo
                        .rsplit('/')
                        .next()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&p.record.repo)
                        .to_owned()
                })
        })
        .collect();
    let mut by_label: HashMap<&str, HashSet<(&str, &str)>> = HashMap::new();
    for (label, p) in raw.iter().zip(prs) {
        by_label
            .entry(label.as_str())
            .or_default()
            .insert((p.record.host.as_str(), p.record.repo.as_str()));
    }
    raw.iter()
        .zip(prs)
        .map(|(label, p)| {
            let collides = by_label.get(label.as_str()).is_some_and(|s| s.len() > 1);
            Some(if collides {
                p.record.repo.clone()
            } else {
                label.clone()
            })
        })
        .collect()
}

fn can_view_pr_files(
    pr: &PullRequestRecord,
    pr_roots: &HashMap<String, String>,
    roots: &[RootRepositoryStatus],
) -> bool {
    let Some((base, head)) = pr.base_ref.as_deref().zip(pr.head_ref.as_deref()) else {
        return false;
    };
    let Some(root_id) = pr_roots.get(&pr.url) else {
        return false;
    };
    head != base
        && roots.iter().any(|r| {
            r.root_id == *root_id && r.state == "repository" && r.branch.as_deref() == Some(head)
        })
}
