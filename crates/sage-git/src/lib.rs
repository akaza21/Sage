pub mod batch;
mod block_patch;
mod block_undo;
pub mod blocks;
pub mod branch_create;
pub mod branch_diff;
mod branch_diff_parse;
mod branches;
pub mod budget;
pub mod change_stamp;
pub mod checkout;
pub mod checkpoints;
mod child_repos;
mod cli;
pub mod clone;
pub mod command_log;
pub mod commit;
pub mod commit_graph;
#[cfg(test)]
mod config_refusal_tests;
pub mod conflict;
pub mod diff;
mod diff_parse;
pub mod file_history;
mod filters;
pub mod gh_program;
mod history;
mod identity;
mod in_progress;
pub mod last_commit;
#[cfg(test)]
mod leftover_lock_tests;
pub mod merge_commit;
pub mod mutation;
mod oid;
mod parse;
pub mod process;
mod project_status;
pub mod public_error;
pub mod pull;
pub mod remote_transport;
mod remotes;
pub mod revert;
pub mod sequence_abort;
mod sequence_continue;
pub mod stash;
mod status;
mod status_cache;
mod status_coalesce;
mod status_numstat;
#[cfg(any(test, feature = "test-support"))]
pub mod test_fixture;
mod workspace;
pub mod worktrees;

pub use crate::branches::{
    BranchDetail, LocalBranchList, delete_merged_branch, list_branches_by_last_commit,
    list_local_branches,
};
pub use crate::child_repos::{
    CHILD_REPOSITORY_STATE, MAX_CHILD_REPOS, discover_child_dirs, parse_child_root_id,
};
#[cfg(feature = "test-support")]
pub use crate::cli::run_git_with_policy;
pub(crate) use crate::cli::{GitOutput, GitProcessPolicy, ensure_success, run_git_with_authority};
pub use crate::cli::{RepositoryBoundary, repository_boundary, run_git};
pub(crate) use crate::diff::repository_diff_base;
pub use crate::parse::MAX_CHANGES as MAX_STATUS_CHANGES;
pub use crate::project_status::{
    complete_project_deferred_status, project_status, project_status_staged,
};
pub use crate::status::{complete_deferred_status, status, status_fast};
pub use crate::status_cache::evict_under_pressure as evict_status_cache_under_pressure;
pub use crate::status_coalesce::{
    DeferredRootWork, DeferredStatusWork, StagedProjectStatus, StatusEnrichment,
    apply_status_enrichment,
};
