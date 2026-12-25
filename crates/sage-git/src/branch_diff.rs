use sage_core::error::AppResult;
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;
use sage_workspace::Workspace;

use crate::branch_diff_parse::{collect_tracked_entries, since_base};

/// The committed files that `head` changed since it left `base`, and whether some are left out.
pub async fn files_since_base(
    workspace: &Workspace,
    base: &str,
    head: &str,
) -> AppResult<(Vec<FileChange>, bool)> {
    let resource_of = |path: &str| {
        Some(ResourceRef {
            root_id: workspace.root_id().into(),
            relative_path: path.into(),
        })
    };
    collect_tracked_entries(workspace, &since_base(base, head)?, resource_of).await
}
