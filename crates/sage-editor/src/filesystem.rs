use std::{
    fs::{self, File},
    io::{Read, Write},
    thread::sleep,
    time::{Duration, Instant, UNIX_EPOCH},
};

use sage_core::error::{AppError, AppResult};
use uuid::Uuid;

use crate::{
    content::{detect_line_ending, fingerprint},
    persistence::EditorPersistence,
};
use sage_domain::{
    editor::{DocumentVersion, PersistedEditorBuffer, TextEncoding},
    resource::ResourceRef,
};
use sage_workspace::{
    MAX_EDITABLE_BYTES, RootIdentity, Workspace, decode_text, leaf_identity,
    open_workspace_text_file,
};

pub(super) use self::platform::HeldParent;

/// One byte past the editor cap, so a read that fills it proves the file is
/// too large whatever earlier metadata reported.
const EDITABLE_READ_PROBE_BYTES: u64 = MAX_EDITABLE_BYTES + 1;
const LONGEST_READ: Duration = Duration::from_secs(1);
const BETWEEN_TRIES: Duration = Duration::from_millis(20);
/// `ERROR_SHARING_VIOLATION` and `ERROR_UNABLE_TO_REMOVE_REPLACED`: nothing was changed.
const IN_USE_ON_WINDOWS: [i32; 2] = [32, 1175];
const BYTES_PER_MEBIBYTE: u64 = 1024 * 1024;

fn is_in_use(error: &std::io::Error) -> bool {
    let code = error.raw_os_error();
    cfg!(windows) && code.is_some_and(|code| IN_USE_ON_WINDOWS.contains(&code))
}

pub(super) struct DiskDocument {
    pub(super) version: DocumentVersion,
    pub(super) canonical_content: String,
    pub(super) line_ending: String,
    pub(super) encoding: TextEncoding,
    pub(super) text_fingerprint: String,
}

impl DiskDocument {
    pub(super) fn holds(&self, text_fingerprint: &str, encoding: TextEncoding) -> bool {
        self.text_fingerprint == text_fingerprint && self.encoding == encoding
    }
}

pub(super) fn read_disk_document(workspace: &Workspace, path: &str) -> AppResult<DiskDocument> {
    let file = open_workspace_text_file(workspace.root(), workspace.root_identity(), path, None)?;
    disk_document_from(&file)
}

/// A File (or folder) that does not exist is `None`.
pub(super) fn read_disk_document_if_present(
    workspace: &Workspace,
    path: &str,
) -> AppResult<Option<DiskDocument>> {
    match read_disk_document(workspace, path) {
        Ok(document) => Ok(Some(document)),
        Err(error) if is_not_found(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn is_not_found(error: &AppError) -> bool {
    matches!(error, AppError::Io(error) if error.kind() == std::io::ErrorKind::NotFound)
}

/// The size check only rejects early; the bounded read through this same
/// handle decides.
fn disk_document_from(file: &File) -> AppResult<DiskDocument> {
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(AppError::InvalidRequest("resource is not a file".into()));
    }
    if metadata.len() > MAX_EDITABLE_BYTES {
        return Err(oversize_error());
    }

    let bytes = read_editable_bytes(file)?;
    let byte_len = bytes.len() as u64;
    let disk_fingerprint = fingerprint(&bytes);
    let (raw_content, encoding) = decode_text(bytes)?;
    let text_fingerprint = if encoding == TextEncoding::Utf8 {
        disk_fingerprint.clone()
    } else {
        fingerprint(raw_content.as_bytes())
    };
    let line_ending = detect_line_ending(&raw_content)?;
    let canonical_content = if line_ending == "crlf" {
        raw_content.replace("\r\n", "\n")
    } else {
        raw_content
    };

    Ok(DiskDocument {
        version: DocumentVersion {
            fingerprint: disk_fingerprint,
            byte_len,
            modified_at: modified_at_millis(&metadata),
        },
        canonical_content,
        line_ending: line_ending.into(),
        encoding,
        text_fingerprint,
    })
}

fn read_editable_bytes(reader: impl Read) -> AppResult<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(EDITABLE_READ_PROBE_BYTES)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_EDITABLE_BYTES {
        return Err(oversize_error());
    }
    Ok(bytes)
}

fn oversize_error() -> AppError {
    AppError::ResourceLimit(format!(
        "file exceeds the {} MiB editor limit",
        MAX_EDITABLE_BYTES / BYTES_PER_MEBIBYTE
    ))
}

pub(super) fn split_contract_path(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

pub(super) fn temporary_contract_path(path: &str) -> AppResult<String> {
    let (parent, file_name) = split_contract_path(path);
    if file_name.is_empty() {
        return Err(AppError::InvalidRequest(
            "file name must not be empty".into(),
        ));
    }
    let temp_name = format!(".{file_name}.sage-{}.tmp", Uuid::new_v4());
    Ok(if parent.is_empty() {
        temp_name
    } else {
        format!("{parent}/{temp_name}")
    })
}

pub(super) fn cleanup_recorded_temp(
    workspace: &Workspace,
    buffer: &PersistedEditorBuffer,
) -> AppResult<()> {
    let Some(temp_path) = &buffer.pending_temp_path else {
        return Ok(());
    };
    if !recorded_temp_is_valid(&buffer.resource.relative_path, temp_path) {
        return Err(AppError::InvalidRequest(
            "recorded editor temporary path is invalid".into(),
        ));
    }
    let (parent, temp_name) = split_contract_path(temp_path);
    let parent = match HeldParent::open(workspace, parent) {
        Ok(parent) => parent,
        Err(error) if is_not_found(&error) => return Ok(()),
        Err(error) => return Err(error),
    };
    match parent.remove(temp_name) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

impl HeldParent {
    /// On Windows the returned handle denies delete sharing, so while it is open
    /// the file cannot be deleted, replaced or renamed.
    pub(super) fn read_document_with_identity(
        &self,
        name: &str,
    ) -> AppResult<(DiskDocument, RootIdentity, File)> {
        let file = self.open_file(name)?;
        let identity = leaf_identity(&file, &file.metadata()?)?;
        Ok((disk_document_from(&file)?, identity, file))
    }

    /// Puts `temp` in the place of `name`, unless `name` no longer holds what `expected` names; then
    /// the text it holds now is returned. Windows refuses while another program or another part of
    /// Sage reads the file, so a reader gets [`LONGEST_READ`] to end, and each try checks the text again.
    pub(super) fn replace_unless_changed(
        &self,
        workspace: &Workspace,
        parent: &str,
        (temp, name): (&str, &str),
        expected: &str,
    ) -> AppResult<Option<DiskDocument>> {
        let started = Instant::now();
        loop {
            let (latest, identity, handle) = self.read_document_with_identity(name)?;
            // Windows cannot replace a file while this handle is open.
            drop(handle);
            if latest.version.fingerprint != expected {
                return Ok(Some(latest));
            }
            let replaced = self
                .ensure_entry_is(name, identity)
                .and_then(|()| self.ensure_named_by(workspace, parent))
                .and_then(|()| self.replace(temp, name));
            match replaced {
                Err(AppError::Io(error))
                    if is_in_use(&error) && started.elapsed() < LONGEST_READ =>
                {
                    sleep(BETWEEN_TRIES);
                }
                replaced => return replaced.map(|()| None),
            }
        }
    }

    pub(super) fn ensure_entry_is(&self, name: &str, expected: RootIdentity) -> AppResult<()> {
        let file = self.open_file(name)?;
        if leaf_identity(&file, &file.metadata()?)? != expected {
            return Err(AppError::InvalidRequest(
                "the file was replaced while it was being saved".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn ensure_named_by(&self, workspace: &Workspace, parent: &str) -> AppResult<()> {
        let still_named = HeldParent::open(workspace, parent)
            .and_then(|fresh| Ok(fresh.identity()? == self.identity()?));
        if !matches!(still_named, Ok(true)) {
            return Err(AppError::InvalidRequest(
                "the file's folder was moved or replaced while it was being saved".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn write_temporary_file(
        &self,
        temp_name: &str,
        permissions: fs::Permissions,
        content: &[u8],
    ) -> AppResult<RootIdentity> {
        let mut file = self.create_new(temp_name)?;
        let identity = leaf_identity(&file, &file.metadata()?)?;
        file.write_all(content)?;
        file.set_permissions(permissions)?;
        file.sync_all()?;
        Ok(identity)
    }
}

impl HeldParent {
    /// `false` when something already has `name`.
    /// The content goes in from `temp_name` without replacing anything, so a File
    /// that appears meanwhile is never touched. The Unix copy fallback is not
    /// atomic: a reader may see the File partly written.
    pub(super) fn create_document(
        &self,
        name: &str,
        temp_name: &str,
        content: &[u8],
    ) -> AppResult<bool> {
        let mut file = self.create_new_document(temp_name)?;
        file.write_all(content)?;
        file.sync_all()?;
        drop(file);
        self.rename_new(temp_name, name)
    }
}

pub(super) fn ensure_path_names(
    workspace: &Workspace,
    path: &str,
    expected: RootIdentity,
) -> AppResult<()> {
    open_workspace_text_file(
        workspace.root(),
        workspace.root_identity(),
        path,
        Some(expected),
    )?;
    Ok(())
}

pub(super) fn cleanup_failed_save(
    store: &dyn EditorPersistence,
    project_id: &str,
    resource: &ResourceRef,
    parent: &HeldParent,
    temp_name: &str,
) {
    let removed = parent.remove(temp_name);
    if removed.is_ok() || removed.is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound) {
        let _ = store.clear_editor_pending_temp(project_id, resource);
    }
}

fn modified_at_millis(metadata: &fs::Metadata) -> Option<u64> {
    metadata
        .modified()
        .ok()
        .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as u64)
}

fn recorded_temp_is_valid(document_path: &str, temp_path: &str) -> bool {
    let (document_parent, file_name) = split_contract_path(document_path);
    let (temp_parent, temp_name) = split_contract_path(temp_path);
    document_parent == temp_parent
        && temp_name.starts_with(&format!(".{file_name}.sage-"))
        && temp_name.ends_with(".tmp")
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "filesystem/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "filesystem/windows.rs"]
mod platform;
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
#[path = "filesystem/other.rs"]
mod platform;
