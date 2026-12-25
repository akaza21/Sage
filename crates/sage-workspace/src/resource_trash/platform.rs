use std::path::Path;
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
use std::sync::Arc;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
use sage_core::error::AppError;
use sage_core::error::AppResult;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
use super::TRASH_NAME;
use crate::RootIdentity;
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
use crate::root_identity_path;
use sage_domain::{file_operations::TrashResourceKind, project::DirectoryListing};

pub(super) struct ParentAuthority<'a> {
    pub(super) root: &'a Path,
    pub(super) expected_root: RootIdentity,
    pub(super) relative_path: &'a str,
}

pub(super) struct TrashObservation {
    pub(super) warning: Option<String>,
    pub(super) listing: AppResult<DirectoryListing>,
    pub(super) source_absent_confirmed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResourceTrashIdentity {
    root: RootIdentity,
    parent: RootIdentity,
    source: RootIdentity,
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[derive(Debug, Clone, Copy)]
struct TrashIdentityProof {
    root: RootIdentity,
    parent: RootIdentity,
    source: RootIdentity,
    kind: TrashResourceKind,
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
#[derive(Debug)]
pub(super) struct ResourceTrashAuthority;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as system;

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use unix as system;

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
mod recycle;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(super) use recycle::{observe_identity, recycle_one};
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(super) use system::ResourceTrashAuthority;

pub(crate) const SUPPORTED: bool = cfg!(any(windows, target_os = "linux", target_os = "macos"));

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub(super) fn recycle_one<C, P, L>(
    authority: ParentAuthority<'_>,
    _source_name: &str,
    _kind: TrashResourceKind,
    _expected_identity: ResourceTrashIdentity,
    _mutation_started: C,
    _preflight: P,
    _list_after: L,
) -> AppResult<TrashObservation>
where
    C: FnOnce(Arc<ResourceTrashAuthority>) + Send + 'static,
    P: FnOnce() -> AppResult<()>,
    L: FnOnce() -> AppResult<DirectoryListing>,
{
    let _ = (
        authority.root,
        authority.expected_root,
        authority.relative_path,
    );
    Err(AppError::Unsupported(
        "recoverable resource trash currently requires the Windows Recycle Bin adapter".into(),
    ))
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub(super) fn observe_identity(
    authority: ParentAuthority<'_>,
    source_name: &str,
    kind: TrashResourceKind,
) -> AppResult<ResourceTrashIdentity> {
    let parent = parent_path(authority.root, authority.relative_path);
    let source = parent.join(source_name);
    let metadata = std::fs::symlink_metadata(&source)?;
    let kind_matches = match kind {
        TrashResourceKind::File => metadata.is_file(),
        TrashResourceKind::EmptyFolder => metadata.is_dir(),
    };
    if metadata.file_type().is_symlink() || !kind_matches {
        return Err(AppError::InvalidRequest(format!(
            "{TRASH_NAME} source kind changed or is a symbolic link"
        )));
    }
    let identity = ResourceTrashIdentity {
        root: root_identity_path(authority.root)?,
        parent: root_identity_path(&parent)?,
        source: root_identity_path(&source)?,
    };
    if identity.root != authority.expected_root {
        return Err(AppError::InvalidRequest(format!(
            "workspace root identity changed before {TRASH_NAME} admission"
        )));
    }
    Ok(identity)
}

fn parent_path(root: &Path, parent_relative: &str) -> std::path::PathBuf {
    if parent_relative.is_empty() {
        root.to_path_buf()
    } else {
        root.join(parent_relative)
    }
}
