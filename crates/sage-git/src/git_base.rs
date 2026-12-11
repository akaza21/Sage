//! The staged (index) version of a File, which the editor gutter compares the
//! live document against (EP-14, AD-7). The gutter shows only unstaged changes,
//! so staging a hunk removes its marker.

use sage_core::error::AppResult;
use serde::Serialize;

use crate::{RepositoryBoundary, ensure_success, repository_boundary, workspace::run_git};
use sage_domain::resource::ResourceRef;
use sage_workspace::Workspace;

/// One `ls-files --stage` record: mode, id, stage and a capped path.
const MAX_INDEX_RECORD_BYTES: usize = 8 * 1024;
/// Matches the frontend large-file degradation threshold (2 MiB): larger files
/// skip Git gutter markers rather than shipping multi-megabyte blobs over IPC.
pub const MAX_GIT_GUTTER_BASE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum FileGitBase {
    /// Untracked, ignored, conflicted, not a text blob, over the editable cap, or
    /// the root is not a repository top level.
    Unavailable,
    /// The staged blob is still `oid`, which the caller already holds.
    Unchanged {
        oid: String,
    },
    Ready {
        oid: String,
        content: String,
    },
}

pub async fn file_git_base(
    workspace: &Workspace,
    resource: &ResourceRef,
    known_oid: Option<&str>,
) -> AppResult<FileGitBase> {
    let relative_path = workspace.validate_resource(resource, false)?;
    if !matches!(
        repository_boundary(workspace.root()).await?,
        RepositoryBoundary::Exact
    ) {
        return Ok(FileGitBase::Unavailable);
    }
    // The boundary is classified first, as status does: the anchored runner
    // needs a repository root and would fail on a plain folder. Both reads
    // then go through it, holding the root and checking its identity, so a
    // swapped root reads nothing.
    // Sage runs Git with `--literal-pathspecs`, so the path is never a glob.
    let entry = run_git(
        workspace,
        &["ls-files", "--stage", "-z", "--", &relative_path],
        MAX_INDEX_RECORD_BYTES,
    )
    .await?;
    ensure_success(&entry)?;
    let Some(oid) = staged_text_blob(&entry.stdout, &relative_path) else {
        return Ok(FileGitBase::Unavailable);
    };
    if known_oid == Some(oid.as_str()) {
        return Ok(FileGitBase::Unchanged { oid });
    }
    let blob = run_git(
        workspace,
        &["cat-file", "blob", &oid],
        MAX_GIT_GUTTER_BASE_BYTES,
    )
    .await?;
    ensure_success(&blob)?;
    if blob.stdout_truncated {
        return Ok(FileGitBase::Unavailable);
    }
    Ok(
        text_content(blob.stdout).map_or(FileGitBase::Unavailable, |content| FileGitBase::Ready {
            oid,
            content,
        }),
    )
}

/// The one stage-0 regular-file entry; a conflicted path has stages 1-3.
fn staged_text_blob(output: &[u8], path: &str) -> Option<String> {
    let mut records = output.split(|byte| *byte == 0).filter(|r| !r.is_empty());
    let record = std::str::from_utf8(records.next()?).ok()?;
    if records.next().is_some() {
        return None;
    }
    let (meta, entry_path) = record.split_once('\t')?;
    let mut fields = meta.split(' ');
    let (mode, oid, stage) = (fields.next()?, fields.next()?, fields.next()?);
    let regular = mode == "100644" || mode == "100755";
    let valid_oid = matches!(oid.len(), 40 | 64) && oid.bytes().all(|b| b.is_ascii_hexdigit());
    (regular && valid_oid && stage == "0" && entry_path == path && fields.next().is_none())
        .then(|| oid.to_owned())
}

const LFS_POINTER_PREFIX: &[u8] = b"version https://git-lfs.github.com/spec/";

/// UTF-8 text without NUL bytes, as the editor would open it. An LFS pointer
/// is not the file's text, so comparing against it would mark every line.
fn text_content(bytes: Vec<u8>) -> Option<String> {
    if bytes.contains(&0) || bytes.starts_with(LFS_POINTER_PREFIX) {
        return None;
    }
    String::from_utf8(bytes).ok()
}
