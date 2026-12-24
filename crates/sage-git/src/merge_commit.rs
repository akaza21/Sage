use std::{io::Read as _, path::Path};

use sage_core::error::{AppError, AppResult};

use sage_workspace::Workspace;

use crate::in_progress::admin_paths;
use crate::oid::{MAX_GIT_OID_BYTES, bounded_oid};

const MAX_MERGE_MESSAGE_BYTES: u64 = 64 * 1024;

/// The message Git wrote for the merge that is in progress.
pub async fn prepared_message(workspace: &Workspace) -> AppResult<String> {
    let [path] = admin_paths(workspace, ["MERGE_MSG"]).await?;
    let mut written = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_MERGE_MESSAGE_BYTES)
        .read_to_end(&mut written)?;
    let written = String::from_utf8_lossy(&written);
    let lines = written.lines().filter(|line| !line.starts_with('#'));
    Ok(lines.collect::<Vec<_>>().join("\n").trim().to_owned())
}

pub(crate) async fn merge_parent_oid(workspace: &Workspace) -> AppResult<String> {
    let merge = crate::workspace::run_git(
        workspace,
        &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"],
        MAX_GIT_OID_BYTES,
    )
    .await?;
    if merge.exit_code() == Some(1) {
        return Err(AppError::Git(
            "Git returned an invalid MERGE_HEAD object identity".into(),
        ));
    }
    crate::ensure_success(&merge)?;
    let merge_oid = bounded_oid(&merge, "MERGE_HEAD")?;
    let head = crate::workspace::run_git(
        workspace,
        &["rev-parse", "--verify", "--quiet", "HEAD"],
        MAX_GIT_OID_BYTES,
    )
    .await?;
    if head.exit_code() == Some(1) {
        return Err(AppError::InvalidRequest(
            "in-progress merge requires an existing HEAD".into(),
        ));
    }
    crate::ensure_success(&head)?;
    let head_oid = bounded_oid(&head, "HEAD")?;
    if merge_oid == head_oid {
        return Err(AppError::InvalidRequest(
            "in-progress merge parent is not distinct".into(),
        ));
    }
    Ok(merge_oid)
}

const MERGE_FILES: [&str; 4] = ["MERGE_HEAD", "MERGE_MSG", "MERGE_MODE", "AUTO_MERGE"];

pub(crate) async fn clear_merge_state(workspace: &Workspace) -> AppResult<()> {
    let paths = admin_paths(workspace, MERGE_FILES).await?;
    for (name, path) in MERGE_FILES.into_iter().zip(paths) {
        remove_admin_regular_file(name, &path, name == "MERGE_HEAD")?;
    }
    Ok(())
}

fn remove_admin_regular_file(marker: &str, path: &Path, required: bool) -> AppResult<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => std::fs::remove_file(path).map_err(Into::into),
        Ok(_) => Err(AppError::Git(format!(
            "Git administrative path {marker} is not a regular file"
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && !required => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(AppError::Git(format!(
            "Git administrative path {marker} is missing"
        ))),
        Err(error) => Err(error.into()),
    }
}
