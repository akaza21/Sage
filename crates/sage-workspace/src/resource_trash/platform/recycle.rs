use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use sage_core::error::{AppError, AppResult};
use sage_domain::{file_operations::TrashResourceKind, project::DirectoryListing};

use super::{
    ParentAuthority, ResourceTrashIdentity, TrashObservation,
    system::{ResourceTrashAuthority, open_authority, recycle, source_absent},
};
use crate::{resource_trash::TRASH_NAME, root_identity_path};

pub(super) fn parent_path(root: &Path, parent_relative: &str) -> PathBuf {
    if parent_relative.is_empty() {
        root.to_path_buf()
    } else {
        root.join(parent_relative)
    }
}

fn identity(authority: &ResourceTrashAuthority) -> ResourceTrashIdentity {
    ResourceTrashIdentity {
        root: authority.proof.root,
        parent: authority.proof.parent,
        source: authority.proof.source,
    }
}

pub(in crate::resource_trash) fn observe_identity(
    parent_authority: ParentAuthority<'_>,
    source_name: &str,
    kind: TrashResourceKind,
) -> AppResult<ResourceTrashIdentity> {
    open_authority(parent_authority, source_name, kind).map(|authority| identity(&authority))
}

fn verify_visible_authority(
    authority: &ResourceTrashAuthority,
    root: &Path,
    parent_relative: &str,
) -> AppResult<()> {
    if root_identity_path(root)? != authority.proof.root
        || root_identity_path(&parent_path(root, parent_relative))? != authority.proof.parent
    {
        return Err(AppError::InvalidRequest(format!(
            "{TRASH_NAME} path authority changed during reconciliation"
        )));
    }
    Ok(())
}

fn observe_listing<L>(
    authority: &ResourceTrashAuthority,
    root: &Path,
    parent_relative: &str,
    list_after: L,
) -> AppResult<DirectoryListing>
where
    L: FnOnce() -> AppResult<DirectoryListing>,
{
    verify_visible_authority(authority, root, parent_relative)?;
    let listing = list_after()?;
    verify_visible_authority(authority, root, parent_relative)?;
    Ok(listing)
}

pub(in crate::resource_trash) fn recycle_one<C, P, L>(
    parent_authority: ParentAuthority<'_>,
    source_name: &str,
    kind: TrashResourceKind,
    expected_identity: ResourceTrashIdentity,
    mutation_started: C,
    preflight: P,
    list_after: L,
) -> AppResult<TrashObservation>
where
    C: FnOnce(Arc<ResourceTrashAuthority>) + Send + 'static,
    P: FnOnce() -> AppResult<()>,
    L: FnOnce() -> AppResult<DirectoryListing>,
{
    let root = parent_authority.root;
    let parent_relative = parent_authority.relative_path;
    preflight()?;
    let authority = open_authority(parent_authority, source_name, kind)?;
    if identity(&authority) != expected_identity {
        return Err(AppError::InvalidRequest(format!(
            "{TRASH_NAME} source identity changed after durable intent admission"
        )));
    }
    let warning = recycle(&authority, mutation_started)?;
    let listing = observe_listing(&authority, root, parent_relative, list_after);
    Ok(TrashObservation {
        warning,
        listing,
        source_absent_confirmed: source_absent(&authority),
    })
}
