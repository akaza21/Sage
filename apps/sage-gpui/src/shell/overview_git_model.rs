//! Pure model behind Overview's Source Control section: deduplicated branches,
//! per-repository ahead/behind and capped dirty counts, honest scope copy, the
//! chat's and current branch's pull requests, and an actionable `gh` hint.

use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::repository::ProjectRepositoryStatus;
use sage_repo_state::ForgeStatus;
use sage_workbench_store::{PullRequestRecord, PullRequestState};

use crate::editor::rail_git_tree::{format_capped_count, is_root_truncated};
use crate::runtime::MAX_GIT_CHANGES;

/// Branch chips shown at most.
pub const MAX_BRANCH_CHIPS: usize = 4;
/// Pull-request rows shown at most.
pub const MAX_PR_ROWS: usize = 3;

/// One Git repository among the project's roots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverviewRepoLine {
    pub branch: String,
    pub ahead: u64,
    pub behind: u64,
    /// Dirty-file count, `300+` once Git's list is capped.
    pub dirty_label: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OverviewGitModel {
    /// Distinct branch names in root order (at most [`MAX_BRANCH_CHIPS`]).
    pub branches: Vec<String>,
    pub repos: Vec<OverviewRepoLine>,
    /// Shown when no root is a readable repository.
    pub scope_message: Option<String>,
    /// The chat's linked pull requests, then the current branch's, by URL.
    pub prs: Vec<PullRequestRecord>,
    pub forge_hint: Option<String>,
}

/// Status label for a pull-request row; `Unknown` is never dressed up as a state.
pub fn pr_state_label(state: PullRequestState) -> &'static str {
    match state {
        PullRequestState::Open => "Open",
        PullRequestState::Draft => "Draft",
        PullRequestState::Merged => "Merged",
        PullRequestState::Closed => "Closed",
        PullRequestState::NotFound => "Not found",
        PullRequestState::Unknown => "Status unavailable",
    }
}

/// Official GitHub-style PR icon per state (Open, Merged, Closed, Draft, NotFound/Unknown).
pub fn pr_state_icon(state: PullRequestState) -> AssetIcon {
    match state {
        PullRequestState::Open => AssetIcon::GitPullRequest,
        PullRequestState::Merged => AssetIcon::GitMerge,
        PullRequestState::Closed => AssetIcon::GitPullRequestClosed,
        PullRequestState::Draft => AssetIcon::GitPullRequestDraft,
        PullRequestState::NotFound | PullRequestState::Unknown => AssetIcon::CircleAlert,
    }
}

/// Semantic icon tint of a pull-request state (GitHub green for Open, purple for Merged).
pub fn pr_state_color(state: PullRequestState, palette: &crate::theme::SagePalette) -> gpui::Hsla {
    match state {
        PullRequestState::Open => palette.success,
        PullRequestState::Merged => palette.pr_merged,
        PullRequestState::Closed => palette.danger,
        PullRequestState::Draft => palette.text_dim,
        PullRequestState::NotFound | PullRequestState::Unknown => palette.text_muted,
    }
}

/// Full hover tooltip and accessible button label for a PR row (preserves state without right-hand
/// text clutter).
pub fn pr_row_tooltip(pr: &PullRequestRecord) -> String {
    let state = pr_state_label(pr.state);
    match pr.title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        Some(title) if !pr.repo.is_empty() => {
            format!("PR #{} · {title} · {state} ({})", pr.number, pr.repo)
        }
        Some(title) => format!("PR #{} · {title} · {state}", pr.number),
        None if !pr.repo.is_empty() => format!("PR #{} · {} · {state}", pr.number, pr.repo),
        None => format!("PR #{} · {state}", pr.number),
    }
}

/// What the user can do about a forge that cannot answer, or `None` when it can.
pub fn forge_hint(status: &ForgeStatus, shows_any: bool, now_ms: i64) -> Option<String> {
    match status {
        ForgeStatus::Ready | ForgeStatus::Unknown => None,
        ForgeStatus::GhMissing => Some("Install GitHub CLI (gh) to see pull request status".into()),
        ForgeStatus::NotAuthenticated => {
            Some("Run `gh auth login` to see pull request status".into())
        }
        ForgeStatus::RateLimited { reset_at_ms } => {
            let minutes = ((reset_at_ms - now_ms).max(0) + 59_999) / 60_000;
            Some(format!(
                "GitHub rate limit reached · retrying in {minutes} min"
            ))
        }
        ForgeStatus::Offline if !shows_any => Some("GitHub is unreachable".into()),
        ForgeStatus::Offline => Some("GitHub is unreachable · showing last known status".into()),
        ForgeStatus::NonGitHubRemote => Some("Pull request status works for GitHub remotes".into()),
    }
}

pub fn build_overview_git_model(
    repositories: &ProjectRepositoryStatus,
    chat_prs: &[PullRequestRecord],
    branch_prs: &[PullRequestRecord],
    forge: Option<&ForgeStatus>,
    now_ms: i64,
    refreshing: bool,
) -> OverviewGitModel {
    let mut branches: Vec<String> = Vec::new();
    let mut repos = Vec::new();
    let mut unavailable: Option<String> = None;
    for root in &repositories.roots {
        if root.state != "repository" {
            if root.state == "unavailable" && unavailable.is_none() {
                unavailable = Some(root.message.clone().unwrap_or_default());
            }
            continue;
        }
        let branch = root
            .branch
            .clone()
            .unwrap_or_else(|| "detached HEAD".into());
        if !branches.contains(&branch) && branches.len() < MAX_BRANCH_CHIPS {
            branches.push(branch.clone());
        }
        let dirty = root.changes.len();
        let truncated = repositories.truncated || is_root_truncated(root);
        repos.push(OverviewRepoLine {
            branch,
            ahead: root.ahead,
            behind: root.behind,
            dirty_label: (dirty > 0 || truncated)
                .then(|| format_capped_count(dirty, MAX_GIT_CHANGES, truncated)),
        });
    }
    let scope_message = repos.is_empty().then(|| match unavailable {
        Some(msg) if !msg.is_empty() => format!("Git status unavailable: {msg}"),
        Some(_) => "Git status unavailable for this project".into(),
        // A cold project has no roots until its first status run lands.
        None if repositories.roots.is_empty() && refreshing => "Checking Git status…".into(),
        None if repositories.roots.is_empty() => "No folder attached to this chat's project".into(),
        None => "No Git repository in this project".into(),
    });
    let mut prs: Vec<PullRequestRecord> = Vec::new();
    for pr in chat_prs.iter().chain(branch_prs) {
        if prs.len() < MAX_PR_ROWS && !prs.iter().any(|p| p.url == pr.url) {
            prs.push(pr.clone());
        }
    }
    let forge_hint = forge.and_then(|status| forge_hint(status, !prs.is_empty(), now_ms));
    OverviewGitModel {
        branches,
        repos,
        scope_message,
        prs,
        forge_hint,
    }
}

/// The model for the active chat, read from the shared repo-state service (memory only).
pub(crate) fn overview_git_model_for(snap: &crate::state::WorkbenchState) -> OverviewGitModel {
    let chat_prs = snap
        .active_chat_id
        .as_deref()
        .and_then(|cid| snap.chat_pull_requests.get(cid))
        .map_or(&[][..], Vec::as_slice);
    let host_id = snap.active_host_id();
    let project = snap
        .active_project
        .as_ref()
        .map(|p| p.id.as_str())
        .filter(|pid| !snap.is_project_private(pid));
    let branch_prs = project.map_or_else(Vec::new, |pid| {
        snap.runtime.branch_pull_requests(host_id, pid)
    });
    let forge = project
        .and_then(|pid| snap.runtime.branch_forge(host_id, pid))
        .map(|(_, status)| status)
        .or_else(|| {
            chat_prs
                .first()
                .map(|pr| snap.runtime.forge_status(host_id, &pr.host))
        });
    build_overview_git_model(
        &snap.repositories,
        chat_prs,
        &branch_prs,
        forge.as_ref(),
        sage_core::time::now_millis(),
        snap.is_git_auto_refreshing(),
    )
}
