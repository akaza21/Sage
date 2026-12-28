use sage_core::error::AppResult;
use sage_host_protocol::rpc::{GitOpResponse, HostRpcError, RepositoryOp};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::list_dir::expand_remote_path;
use crate::local_engine::{LocalHostEngine, map_app_error};

pub(crate) fn invalid(error: impl std::fmt::Display) -> HostRpcError {
    HostRpcError::InvalidRequest {
        message: error.to_string(),
    }
}

pub(crate) fn read<T: DeserializeOwned>(sent: Value) -> Result<T, HostRpcError> {
    serde_json::from_value(sent).map_err(invalid)
}

pub(crate) fn sent<T: Serialize>(result: AppResult<T>) -> Result<Value, HostRpcError> {
    serde_json::to_value(result.map_err(map_app_error)?).map_err(invalid)
}

pub(crate) fn answer<T: Serialize>(result: AppResult<T>) -> Result<GitOpResponse, HostRpcError> {
    sent(result).map(|json| GitOpResponse::Value { json })
}

pub(crate) fn handle_repository_op(
    engine: &LocalHostEngine,
    project: &str,
    root: &str,
    op: RepositoryOp,
) -> Result<GitOpResponse, HostRpcError> {
    match op {
        RepositoryOp::BranchHint => answer(Ok(engine.repo_state().project_branch_hint(project))),
        RepositoryOp::GraphRefs => {
            let bytes = engine.graph_refs(project, root).map_err(map_app_error)?;
            Ok(GitOpResponse::Bytes { bytes })
        }
        RepositoryOp::CommitGraph { from } => {
            let from = from.map(read).transpose()?;
            answer(engine.commit_graph(project, root, from))
        }
        RepositoryOp::CommitGraphWithRefs { refs, count } => {
            answer(engine.commit_graph_with_refs(project, root, &refs, count))
        }
        RepositoryOp::CommitFiles { oid } => answer(engine.commit_files(project, root, &oid)),
        RepositoryOp::FilesSinceBase { base, head } => {
            answer(engine.files_since_base(project, root, &base, &head))
        }
        RepositoryOp::MergeMessage => answer(engine.git_merge_message(project, root)),
        RepositoryOp::Stashes => answer(engine.git_stashes(project, root)),
        RepositoryOp::SaveStash { message } => {
            answer(engine.git_save_stash(project, root, message.as_deref()))
        }
        RepositoryOp::RestoreStash { oid, keep } => {
            answer(engine.git_restore_stash(project, root, &oid, keep))
        }
        RepositoryOp::DropStash { oid } => answer(engine.git_drop_stash(project, root, &oid)),
        RepositoryOp::DeleteMergedBranch { branch } => {
            answer(engine.git_delete_merged_branch(project, root, &branch))
        }
        RepositoryOp::ContinueRebase => answer(engine.git_continue_rebase(project, root)),
        RepositoryOp::ContinueCherryPick => answer(engine.git_continue_cherry_pick(project, root)),
        RepositoryOp::ContinueRevert => answer(engine.git_continue_revert(project, root)),
        RepositoryOp::AbortSequence => answer(engine.git_abort_sequence(project, root)),
        RepositoryOp::UndoLastCommit { shown_sha } => {
            answer(engine.git_undo_last_commit(project, root, &shown_sha))
        }
        RepositoryOp::AddWorktree { branch, folder } => {
            let folder = expand_remote_path(&folder)?;
            answer(engine.git_add_worktree(project, root, &branch, &folder.to_string_lossy()))
        }
        RepositoryOp::CheckWorktreeIsFree { shown, users } => {
            let now = engine.worktree_and_users_now(project, root, read(shown)?, read(users)?);
            answer(now.and_then(|(shown, users)| engine.refuse_worktree_in_use(&shown, &users)))
        }
        RepositoryOp::UnsavedWorktreeWork { shown } => {
            answer(Ok(engine.unsaved_work_in_worktree(&read(shown)?)))
        }
        RepositoryOp::RemoveWorktree { shown, users } => {
            let now = engine.worktree_and_users_now(project, root, read(shown)?, read(users)?);
            answer(now.and_then(|(shown, users)| {
                engine.git_remove_worktree(project, root, &shown, &users)
            }))
        }
        RepositoryOp::RemoveEmptyFolder { folder } => {
            answer(Ok(engine.remove_empty_folder(&expand_remote_path(&folder)?)))
        }
    }
}
