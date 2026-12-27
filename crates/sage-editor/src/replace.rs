use std::{
    collections::HashSet,
    sync::{LazyLock, Mutex},
};

use sage_core::{
    error::{AppError, AppResult},
    sync::lock,
};

use crate::content::{
    encode_materialized, fingerprint, materialize_content, reject_oversized_materialized,
    reject_unsupported_content,
};
use crate::{
    filesystem::{
        HeldParent, ensure_path_names, read_disk_document, split_contract_path,
        temporary_contract_path,
    },
    persistence::EditorPersistence,
    resource::normalized_resource,
};
use sage_domain::{
    editor::{PersistedEditorBuffer, ReplaceRecord, TextEncoding},
    resource::ResourceRef,
};
use sage_workspace::{Workspace, detect_line_ending, directory_skip::protected_workspace_name};

/// Windows-1252 Files whose replaced text is plain ASCII, by project, root, path
/// and fingerprint: undoing the replace needs their encoding again.
static WESTERN_NOW_ASCII: LazyLock<Mutex<HashSet<NotedKey>>> = LazyLock::new(Mutex::default);
type NotedKey = (String, String, String, String);
const MAX_NOTED: usize = 8192;

/// `content` has `\n` line ends, or its own when `line_ending` is mixed; restored on write.
pub struct ReplaceSource {
    pub resource: ResourceRef,
    pub fingerprint: String,
    pub content: String,
    pub line_ending: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum DiskReplace {
    Written {
        fingerprint: String,
        count: u64,
    },
    Stale,
    NoMatches,
    /// Replaced, but not proven durable or in place, so also kept as unsaved edits.
    KeptUnsaved {
        count: u64,
    },
}

/// `replaced` in the File's `line_ending`; refused if line ends would change.
pub fn replaced_file_text(original: &str, replaced: &str, line_ending: &str) -> AppResult<String> {
    reject_unsupported_content(replaced)?;
    let materialized = materialize_content(replaced, line_ending);
    let [before, after] = [original, replaced].map(|text| text.matches('\r').count());
    let lost_some = line_ending == "mixed" && after < before;
    if detect_line_ending(&materialized) != line_ending || after > before || lost_some {
        return Err(AppError::InvalidRequest(
            "the replaced text would change the File's line endings".into(),
        ));
    }
    reject_oversized_materialized(materialized.as_bytes())?;
    Ok(materialized.into_owned())
}

pub fn read_for_replace(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    resource: &ResourceRef,
) -> AppResult<ReplaceSource> {
    let resource = admitted(store, workspace, resource)?;
    let disk = read_disk_document(workspace, &resource.relative_path)?;
    Ok(ReplaceSource {
        resource,
        fingerprint: disk.version.fingerprint,
        content: disk.canonical_content,
        line_ending: disk.line_ending,
    })
}

/// `edit` returns the new `\n`-ended text and its match count; the write
/// restores the File's line endings.
pub fn replace_on_disk(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    resource: &ResourceRef,
    expected_fingerprint: &str,
    edit: impl FnOnce(&str) -> AppResult<(String, u64)>,
) -> AppResult<DiskReplace> {
    let resource = admitted(store, workspace, resource)?;
    let project_id = workspace.project_id();
    let path = resource.relative_path.clone();
    let disk = read_disk_document(workspace, &path)?;
    if disk.version.fingerprint != expected_fingerprint {
        return Ok(DiskReplace::Stale);
    }
    let (content, count) = edit(&disk.canonical_content)?;
    if count == 0 {
        return Ok(DiskReplace::NoMatches);
    }
    let materialized = replaced_file_text(&disk.canonical_content, &content, &disk.line_ending)?;
    let key = |fingerprint: &str| {
        let root = resource.root_id.clone();
        (project_id.into(), root, path.clone(), fingerprint.into())
    };
    let was_western = disk.encoding == TextEncoding::Windows1252
        || lock(&WESTERN_NOW_ASCII).contains(&key(expected_fingerprint));
    let western = was_western
        .then(|| encode_materialized(&materialized, TextEncoding::Windows1252))
        .and_then(Result::ok);
    let encoded = match western {
        Some(encoded) => encoded,
        None => encode_materialized(&materialized, disk.encoding)?,
    };
    let replaced_fingerprint = fingerprint(materialized.as_bytes());
    let written_fingerprint = fingerprint(&encoded);
    if was_western && encoded.is_ascii() {
        let mut noted = lock(&WESTERN_NOW_ASCII);
        if noted.len() >= MAX_NOTED {
            noted.clear();
        }
        noted.insert(key(&written_fingerprint));
    }

    let (parent_path, file_name) = split_contract_path(&path);
    let parent = HeldParent::open(workspace, parent_path)?;
    let permissions = parent.open_file(file_name)?.metadata()?.permissions();
    if permissions.readonly() {
        return Err(AppError::InvalidRequest("it is read-only".into()));
    }
    let temp_path = temporary_contract_path(&path)?;
    let (_, temp_name) = split_contract_path(&temp_path);
    // Recorded before the temporary file exists, as a save records it, so a
    // crash from here on leaves startup recovery a temporary file to remove.
    store.record_replace_in_progress(
        project_id,
        &PersistedEditorBuffer {
            resource: resource.clone(),
            base_fingerprint: disk.version.fingerprint.clone(),
            base_byte_len: disk.version.byte_len,
            base_modified_at: disk.version.modified_at,
            line_ending: disk.line_ending.clone(),
            byte_len: content.len() as u64,
            content,
            buffer_fingerprint: replaced_fingerprint.clone(),
            revision: 1,
            pending_temp_path: Some(temp_path.clone()),
        },
    )?;
    let record = ReplaceRecord {
        resource: &resource,
        temp_path: &temp_path,
        fingerprint: &replaced_fingerprint,
    };
    // A temporary file that stays leaves the record for recovery, holding the
    // File's own text, so recovery removes the file and keeps nothing.
    let abandon = || {
        let settled = match parent.remove(temp_name) {
            Ok(()) => store.delete_replace_record(project_id, &record),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                store.delete_replace_record(project_id, &record)
            }
            Err(_) => store.neutralize_replace_record(
                project_id,
                &record,
                &disk.canonical_content,
                &disk.text_fingerprint,
            ),
        };
        if let Err(error) = settled {
            tracing::warn!(%error, "abandoned replace record could not be settled");
        }
    };
    let keep_unsaved = || -> AppResult<DiskReplace> {
        if let Err(error) = store.keep_replace_as_unsaved(project_id, &record) {
            tracing::warn!(%error, "unproven replace could not be kept as unsaved edits");
        }
        Ok(DiskReplace::KeptUnsaved { count })
    };
    let installed = match parent.write_temporary_file(temp_name, permissions, &encoded) {
        Ok(identity) => identity,
        Err(error) => {
            abandon();
            return Err(error);
        }
    };
    // Read again just before the replace: a write since the first read
    // makes the matches stale.
    let names = (temp_name, file_name);
    match parent.replace_unless_changed(workspace, parent_path, names, expected_fingerprint) {
        Ok(None) => {}
        Ok(Some(_)) => {
            abandon();
            return Ok(DiskReplace::Stale);
        }
        Err(error) => {
            abandon();
            return Err(error);
        }
    }
    // The File is replaced from here on: what follows can only fail to
    // prove it, never undo it, so none of it reports the File as refused.
    if let Err(error) = parent.sync() {
        tracing::warn!(%error, "replaced File's folder could not be synced");
        return keep_unsaved();
    }
    // As a save does, the record is cleared only once the installed File is
    // proven, through the held folder (identity and bytes) and by path from
    // the verified root. Until then it stays, as unsaved edits holding the
    // replaced text, and recovery settles it.
    let verified =
        parent
            .read_document_with_identity(file_name)
            .and_then(|(written, identity, handle)| {
                if identity != installed || written.version.fingerprint != written_fingerprint {
                    return Err(AppError::InvalidRequest(
                        "the replaced File was changed again".into(),
                    ));
                }
                parent.ensure_named_by(workspace, parent_path)?;
                ensure_path_names(workspace, &path, installed)?;
                Ok(handle)
            });
    let Ok(_verified_target) = verified else {
        return keep_unsaved();
    };
    // A record left behind matches the File on disk, so recovery drops it.
    if let Err(error) = store.delete_replace_record(project_id, &record) {
        tracing::warn!(%error, "replace recovery record could not be cleared");
    }
    Ok(DiskReplace::Written {
        fingerprint: written_fingerprint,
        count,
    })
}

fn admitted(
    store: &dyn EditorPersistence,
    workspace: &Workspace,
    resource: &ResourceRef,
) -> AppResult<ResourceRef> {
    let resource = normalized_resource(workspace, resource)?;
    if resource
        .relative_path
        .split('/')
        .any(protected_workspace_name)
    {
        return Err(AppError::InvalidRequest(
            "Sage doesn't replace in protected folders such as .git".into(),
        ));
    }
    if store
        .editor_buffer(workspace.project_id(), &resource)?
        .is_some()
    {
        return Err(AppError::InvalidRequest(
            "it has unsaved changes in the editor".into(),
        ));
    }
    Ok(resource)
}
