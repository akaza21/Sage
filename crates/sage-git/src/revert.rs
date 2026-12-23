use sage_core::error::AppResult;

use crate::{
    budget,
    sequence_continue::{Sequence, continue_sequence},
};
use sage_workspace::Workspace;

pub async fn continue_revert(workspace: &Workspace) -> AppResult<()> {
    continue_revert_with_policy(
        workspace,
        crate::GitProcessPolicy::mutation(budget::UNTIL_DONE),
    )
    .await
}

pub(crate) async fn continue_revert_with_policy(
    workspace: &Workspace,
    process_policy: crate::GitProcessPolicy,
) -> AppResult<()> {
    continue_sequence(workspace, Sequence::Revert, process_policy).await
}
