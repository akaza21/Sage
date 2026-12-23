use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};

use sage_core::error::AppResult;
use sage_domain::{
    editor::{DocumentVersion, EditorDocument},
    resource::ResourceRef,
};
use sage_workspace::Workspace;

use crate::filesystem::{DiskDocument, is_not_found, split_contract_path};
use crate::projection::{ABSENT_FINGERPRINT, clean_document};

/// Only a File opened here, or one with a durable buffer, may take an absent
/// base: otherwise the WebView could create any file by naming a missing path.
/// Each maps to the fingerprint of the version opened.
static OPENED: LazyLock<Mutex<HashMap<OpenedKey, String>>> = LazyLock::new(Mutex::default);
/// Project, root and canonical path.
type OpenedKey = (String, String, String);
/// Bounds the map; past it, the map starts again, and a File opened before
/// that and deleted before any edit was persisted cannot be kept.
const MAX_OPENED: usize = 8192;

fn opened_key(workspace: &Workspace, resource: &ResourceRef) -> OpenedKey {
    (
        workspace.project_id().into(),
        resource.root_id.clone(),
        resource.relative_path.clone(),
    )
}

pub(super) fn note_opened(workspace: &Workspace, resource: &ResourceRef, fingerprint: &str) {
    let mut opened = OPENED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if opened.len() >= MAX_OPENED {
        opened.clear();
    }
    opened.insert(opened_key(workspace, resource), fingerprint.into());
}

pub(crate) fn opened_document(
    workspace: &Workspace,
    resource: ResourceRef,
    disk: DiskDocument,
) -> EditorDocument {
    note_opened(workspace, &resource, &disk.version.fingerprint);
    clean_document(resource, disk)
}

pub(crate) fn opened_at(workspace: &Workspace, resource: &ResourceRef) -> Option<String> {
    OPENED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&opened_key(workspace, resource))
        .cloned()
}

pub(super) fn admits_unbuffered_snapshot(
    workspace: &Workspace,
    resource: &ResourceRef,
    base: &DocumentVersion,
    disk: Option<&DiskDocument>,
) -> bool {
    let was_opened_at_base =
        || opened_at(workspace, resource).is_some_and(|opened| opened == base.fingerprint);
    match disk {
        Some(disk) if disk.version.fingerprint == base.fingerprint => true,
        _ => base.fingerprint != ABSENT_FINGERPRINT && was_opened_at_base(),
    }
}

/// For a path that no longer exists, its nearest existing folder must be
/// spelled canonically; the missing names are only checked for form. Two
/// spellings of one missing name cannot both hold a buffer: a buffer starts
/// only from an opened File or a File on disk, whose path is canonical.
fn validated_path(workspace: &Workspace, resource: &ResourceRef) -> AppResult<String> {
    match workspace.validate_resource(resource, false) {
        Err(error) if is_not_found(&error) => {}
        result => return result,
    }
    let mut folder = split_contract_path(&resource.relative_path).0;
    loop {
        let candidate = ResourceRef {
            root_id: resource.root_id.clone(),
            relative_path: folder.into(),
        };
        match workspace.validate_resource(&candidate, true) {
            Ok(_) => return Ok(resource.relative_path.clone()),
            Err(error) if is_not_found(&error) && !folder.is_empty() => {
                folder = split_contract_path(folder).0;
            }
            Err(error) => return Err(error),
        }
    }
}

pub(crate) fn normalized_resource(
    workspace: &Workspace,
    resource: &ResourceRef,
) -> AppResult<ResourceRef> {
    Ok(ResourceRef {
        root_id: workspace.root_id().into(),
        relative_path: validated_path(workspace, resource)?,
    })
}
