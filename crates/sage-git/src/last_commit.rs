use sage_core::error::{AppError, AppResult};
use sage_workspace::Workspace;

use crate::commit::{normalize_message, symbolic_head_ref};
use crate::workspace::{run_git, run_git_with_policy};
use crate::{GitProcessPolicy, budget};

const MAX_COMMIT_LINE_BYTES: usize = 4 * 1024;
const MAX_MESSAGE_BYTES: usize = 64 * 1024;

pub async fn amend_last_commit(
    workspace: &Workspace,
    shown_sha: &str,
    message: Option<&str>,
) -> AppResult<()> {
    let message = message.map(normalize_message).transpose()?;
    admit_unpublished(workspace, shown_sha, "Amend").await?;
    crate::filters::refuse_staged_without_lfs(workspace).await?;
    let identity = crate::identity::required(workspace.root()).await?;
    let mut arguments: Vec<&str> = identity
        .iter()
        .map(String::as_str)
        .chain(["user.useConfigOnly=true", "commit.gpgSign=false"])
        .flat_map(|setting| ["-c", setting])
        .collect();
    arguments.extend(["commit", "--amend", "--quiet", "--cleanup=verbatim"]);
    arguments.extend(match &message {
        Some(message) => ["-m", message],
        None => ["--no-edit", "--"],
    });
    run_mutation(workspace, &arguments).await
}

pub async fn undo_last_commit(workspace: &Workspace, shown_sha: &str) -> AppResult<String> {
    let parents = admit_unpublished(workspace, shown_sha, "Undo").await?;
    let [parent] = parents.as_slice() else {
        return Err(AppError::InvalidRequest(
            "Only a commit with one commit before it can be undone, not the first one or a merge."
                .into(),
        ));
    };
    let shown = run_git(
        workspace,
        &[
            "show",
            "-s",
            "--no-show-signature",
            "--format=%B",
            shown_sha,
        ],
        MAX_MESSAGE_BYTES,
    )
    .await?;
    crate::ensure_success(&shown)?;
    let message = String::from_utf8_lossy(&shown.stdout).trim().to_owned();
    let undo = ["update-ref", "-m", "reset: Sage", "HEAD", parent, shown_sha];
    run_mutation(workspace, &undo).await?;
    Ok(message)
}

async fn admit_unpublished(
    workspace: &Workspace,
    shown_sha: &str,
    action: &str,
) -> AppResult<Vec<String>> {
    crate::remote_transport::admit_idle_repository(workspace, action).await?;
    symbolic_head_ref(workspace).await?;
    let head = run_git(
        workspace,
        &["rev-list", "--parents", "--max-count=1", "HEAD"],
        MAX_COMMIT_LINE_BYTES,
    )
    .await?;
    crate::ensure_success(&head)?;
    let head = String::from_utf8_lossy(&head.stdout);
    let mut commits = head.split_whitespace();
    if commits.next() != Some(shown_sha) {
        return Err(AppError::InvalidRequest(
            "The last commit changed since it was shown. Look again first.".into(),
        ));
    }
    let contains = format!("--contains={shown_sha}");
    let published = run_git(
        workspace,
        &["for-each-ref", "--count=1", &contains, "refs/remotes"],
        MAX_COMMIT_LINE_BYTES,
    )
    .await?;
    crate::ensure_success(&published)?;
    if !published.stdout.is_empty() {
        return Err(AppError::InvalidRequest(
            "The last commit is already pushed, and Sage never forces a push. Make a new commit instead."
                .into(),
        ));
    }
    Ok(commits.map(str::to_owned).collect())
}

async fn run_mutation(workspace: &Workspace, arguments: &[&str]) -> AppResult<()> {
    let policy = GitProcessPolicy::mutation(budget::MUTATION);
    let output = run_git_with_policy(workspace, arguments, MAX_MESSAGE_BYTES, policy).await?;
    crate::ensure_success(&output)
}
