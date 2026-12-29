//! Pure model behind Overview's Source Control section: the folder,
//! branch, ahead/behind and capped dirty counts, honest scope copy, the
//! chat's and current branch's pull requests, and an actionable `gh` hint.

use gpui::Hsla;
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::time::now_millis;
use sage_domain::repository::ProjectRepositoryStatus;
use sage_repo_state::ForgeStatus;
use sage_workbench_store::{PullRequestRecord, PullRequestState};

use crate::editor::rail_git_tree::{format_capped_count, is_root_truncated};
use crate::runtime::MAX_GIT_CHANGES;
use crate::theme::SagePalette;

const MAX_PR_ROWS: usize = 3;

/// One Git repository among the project's roots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverviewRepoLine {
    pub folder: Option<String>,
    pub branch: String,
    pub ahead: u64,
    pub behind: u64,
    /// Dirty-file count, `300+` once Git's list is capped.
    pub dirty_label: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct OverviewGitModel {
    pub repos: Vec<OverviewRepoLine>,
    /// A cold project has no roots until its first status run lands.
    pub is_checking: bool,
    /// Shown when no root is a readable repository.
    pub scope_message: Option<String>,
    /// The chat's linked pull requests, then the current branch's, by URL.
    pub prs: Vec<PullRequestRecord>,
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

/// What the user can do about a forge that cannot answer, or `None` when it can.
pub fn forge_hint(status: &ForgeStatus, shows_any: bool, now_ms: i64) -> Option<String> {
    let hint = match status {
        ForgeStatus::Ready | ForgeStatus::Unknown => return None,
        ForgeStatus::GhMissing => "Install GitHub CLI (gh) to see pull request status",
        ForgeStatus::NotAuthenticated => "Run `gh auth login` to see pull request status",
        ForgeStatus::RateLimited { reset_at_ms } => {
            let minutes = ((reset_at_ms - now_ms).max(0) + 59_999) / 60_000;
            return Some(format!(
                "GitHub rate limit reached · retrying in {minutes} min"
            ));
        }
        ForgeStatus::Offline if !shows_any => "GitHub is unreachable",
        ForgeStatus::Offline => "GitHub is unreachable · showing last known status",
        ForgeStatus::NonGitHubRemote => "Pull request status works for GitHub remotes",
    };
    Some(hint.to_owned())
}

fn build_overview_git_model(
    repositories: &ProjectRepositoryStatus,
    folder_name: impl Fn(&str) -> Option<String>,
    chat_prs: &[PullRequestRecord],
    branch_prs: &[PullRequestRecord],
    forge: Option<&ForgeStatus>,
    refreshing: bool,
    is_unread: bool,
) -> OverviewGitModel {
    let roots = &repositories.roots;
    let repos = roots.iter().filter(|root| root.state == "repository");
    let repos = repos.map(|root| {
        let dirty = root.changes.len();
        let truncated = repositories.truncated || is_root_truncated(root);
        OverviewRepoLine {
            folder: folder_name(&root.root_id),
            branch: (root.branch.clone()).unwrap_or_else(|| "detached HEAD".into()),
            ahead: root.ahead,
            behind: root.behind,
            dirty_label: (dirty > 0 || truncated)
                .then(|| format_capped_count(dirty, MAX_GIT_CHANGES, truncated)),
        }
    });
    let repos: Vec<_> = repos.collect();
    let unavailable = roots.iter().find(|root| root.state == "unavailable");
    let is_checking = roots.is_empty() && refreshing;
    let scope_message = (repos.is_empty() && !is_checking).then(|| match unavailable {
        Some(root) => match root.message.as_deref() {
            None | Some("") => "Git status unavailable for this project".into(),
            Some(message) => format!("Git status unavailable: {message}"),
        },
        None if is_unread => "Could not check Git status".into(),
        None if roots.is_empty() => "This project has no folder".into(),
        None => "No Git repository in this project".into(),
    });
    let mut prs: Vec<PullRequestRecord> = Vec::new();
    for pr in chat_prs.iter().chain(branch_prs) {
        if prs.len() < MAX_PR_ROWS && !prs.iter().any(|p| p.url == pr.url) {
            prs.push(pr.clone());
        }
    }
    let forge_hint = forge.and_then(|status| forge_hint(status, !prs.is_empty(), now_millis()));
    OverviewGitModel {
        repos,
        is_checking,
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
    let mut model = build_overview_git_model(
        &snap.repositories,
        |root_id| snap.root_display_name(root_id).map(str::to_owned),
        chat_prs,
        &branch_prs,
        forge.as_ref(),
        snap.is_git_auto_refreshing(),
        snap.lacks_git_status(),
    );
    if project.is_none() && snap.repositories.roots.is_empty() {
        model.scope_message = Some("No project chosen".into());
    }
    model
}
