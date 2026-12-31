use std::{
    fs::{self, File},
    io::Read,
    path::Path,
    thread::sleep,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use sage_core::error::{AppError, AppResult};
use uuid::Uuid;

use crate::content::{canonicalize_editor_content, fingerprint};
use sage_domain::editor::{DocumentVersion, PersistedEditorBuffer, TextEncoding};
use sage_workspace::{
    MAX_EDITABLE_BYTES, RootIdentity, Workspace, decode_text, detect_line_ending, leaf_identity,
    open_workspace_text_file,
};

mod direct;

pub use self::direct::DiskFileStat;
pub(crate) use self::direct::{
    ConditionalDiskRead, PreSwapCheck, TrustedDiskHint, read_disk_document_if_changed,
    stat_disk_document, stat_from_metadata,
};
pub(super) use self::platform::HeldParent;

/// One byte past the editor cap, so a read that fills it proves the file is
/// too large whatever earlier metadata reported.
const EDITABLE_READ_PROBE_BYTES: u64 = MAX_EDITABLE_BYTES + 1;
const LONGEST_READ: Duration = Duration::from_secs(1);
const BETWEEN_TRIES: Duration = Duration::from_millis(20);
const LONGEST_NAME_IN_TEMP: usize = 200;
const BYTES_PER_MEBIBYTE: u64 = 1024 * 1024;

pub(super) fn wait_while_in_use<T>(mut attempt: impl FnMut() -> AppResult<T>) -> AppResult<T> {
    let started = Instant::now();
    loop {
        match attempt() {
            Err(error) if error.is_file_in_use() && started.elapsed() < LONGEST_READ => {
                sleep(BETWEEN_TRIES);
            }
            done => return done,
        }
    }
}

/// Another program that shares nothing gets [`LONGEST_READ`] to close the file.
pub(super) fn open_when_free(
    root: &Path,
    root_identity: RootIdentity,
    path: &str,
    expected: Option<RootIdentity>,
) -> AppResult<File> {
    wait_while_in_use(|| open_workspace_text_file(root, root_identity, path, expected))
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
    read_when_free(workspace, path, disk_document_from)
}

/// A locked range only shows when the file is read, so each try opens and reads it.
fn read_when_free<T>(
    workspace: &Workspace,
    path: &str,
    read: impl Fn(&File) -> AppResult<T>,
) -> AppResult<T> {
    wait_while_in_use(|| {
        let (root, identity) = (workspace.root(), workspace.root_identity());
        read(&open_workspace_text_file(root, identity, path, None)?)
    })
}

pub(super) fn read_disk_document_with_stat(
    workspace: &Workspace,
    path: &str,
) -> AppResult<(DiskDocument, DiskFileStat)> {
    read_when_free(workspace, path, disk_document_and_stat_from)
}

fn disk_document_and_stat_from(file: &File) -> AppResult<(DiskDocument, DiskFileStat)> {
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(AppError::InvalidRequest(
            "resource is not a regular file".into(),
        ));
    }
    if metadata.len() > MAX_EDITABLE_BYTES {
        return Err(oversize_error());
    }
    let bytes = read_editable_bytes(file)?;
    let stat = stat_from_metadata(file, &metadata)?;
    let doc = disk_document_from_bytes(&metadata, bytes)?;
    Ok((doc, stat))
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
        return Err(AppError::InvalidRequest(
            "resource is not a regular file".into(),
        ));
    }
    if metadata.len() > MAX_EDITABLE_BYTES {
        return Err(oversize_error());
    }

    let bytes = read_editable_bytes(file)?;
    disk_document_from_bytes(&metadata, bytes)
}

pub(super) fn disk_document_from_bytes(
    metadata: &fs::Metadata,
    bytes: Vec<u8>,
) -> AppResult<DiskDocument> {
    let disk_fingerprint = fingerprint(&bytes);
    disk_document_from_bytes_with_fp(metadata, bytes, disk_fingerprint)
}

pub(super) fn disk_document_from_bytes_with_fp(
    metadata: &fs::Metadata,
    bytes: Vec<u8>,
    disk_fingerprint: String,
) -> AppResult<DiskDocument> {
    let byte_len = bytes.len() as u64;
    let (raw_content, encoding) = decode_text(bytes)?;
    let text_fingerprint = if encoding == TextEncoding::Utf8 {
        disk_fingerprint.clone()
    } else {
        fingerprint(raw_content.as_bytes())
    };
    let line_ending = detect_line_ending(&raw_content);
    let canonical_content = canonicalize_editor_content(raw_content, line_ending);

    Ok(DiskDocument {
        version: DocumentVersion {
            fingerprint: disk_fingerprint,
            byte_len,
            modified_at: modified_at_millis(metadata),
        },
        canonical_content,
        line_ending: line_ending.into(),
        encoding,
        text_fingerprint,
    })
}

pub(super) fn read_editable_bytes(reader: impl Read) -> AppResult<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(EDITABLE_READ_PROBE_BYTES)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_EDITABLE_BYTES {
        return Err(oversize_error());
    }
    Ok(bytes)
}

pub(super) fn oversize_error() -> AppError {
    AppError::ResourceLimit(format!(
        "file exceeds the {} MiB editor limit",
        MAX_EDITABLE_BYTES / BYTES_PER_MEBIBYTE
    ))
}

pub(super) fn split_contract_path(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

fn temp_prefix(file_name: &str) -> String {
    if file_name.len() > LONGEST_NAME_IN_TEMP {
        return format!(".{}.sage-", fingerprint(file_name.as_bytes()));
    }
    format!(".{file_name}.sage-")
}

pub(super) fn temporary_contract_path(path: &str) -> AppResult<String> {
    let (parent, file_name) = split_contract_path(path);
    if file_name.is_empty() {
        return Err(AppError::InvalidRequest(
            "file name must not be empty".into(),
        ));
    }
    let temp_name = format!("{}{}.tmp", temp_prefix(file_name), Uuid::new_v4());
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
        wait_while_in_use(|| {
            let (latest, identity, handle) = self.read_document_with_identity(name)?;
            // Windows cannot replace a file while this handle is open.
            drop(handle);
            if latest.version.fingerprint != expected {
                return Ok(Some(latest));
            }
            self.ensure_entry_is(name, identity)?;
            self.ensure_named_by(workspace, parent)?;
            self.replace(temp, name).map(|()| None)
        })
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
}

pub(super) fn cleanup_stale_file_temps(
    workspace: &Workspace,
    parent: &HeldParent,
    parent_path: &str,
    file_name: &str,
    keep_temp: Option<&str>,
    min_age: Duration,
) {
    const MAX_SCAN_ENTRIES: usize = 4_096;
    if file_name.is_empty() || parent.ensure_named_by(workspace, parent_path).is_err() {
        return;
    }
    let dir = if parent_path.is_empty() {
        workspace.root().to_path_buf()
    } else {
        workspace.root().join(parent_path)
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let prefix = temp_prefix(file_name);
    let now = SystemTime::now();
    for entry in entries.take(MAX_SCAN_ENTRIES).flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if Some(name) == keep_temp || !name.starts_with(&prefix) || !name.ends_with(".tmp") {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let stale = min_age.is_zero()
            || meta
                .modified()
                .ok()
                .and_then(|m| now.duration_since(m).ok())
                .is_some_and(|age| age >= min_age);
        if stale {
            let _ = parent.remove(name);
        }
    }
}

pub(super) fn ensure_path_names(
    workspace: &Workspace,
    path: &str,
    expected: RootIdentity,
) -> AppResult<()> {
    open_when_free(
        workspace.root(),
        workspace.root_identity(),
        path,
        Some(expected),
    )?;
    Ok(())
}

pub(super) fn modified_at_millis(metadata: &fs::Metadata) -> Option<u64> {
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
        && temp_name.starts_with(&temp_prefix(file_name))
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
