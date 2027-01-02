use std::{
    fs::{self, File},
    io::Write,
    time::UNIX_EPOCH,
};

use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{DocumentVersion, TextEncoding};
use sage_workspace::{
    MAX_EDITABLE_BYTES, RootIdentity, Workspace, decode_text, detect_line_ending, leaf_identity,
};

use super::{
    DiskDocument, HeldParent, disk_document_from_bytes, disk_document_from_bytes_with_fp,
    ensure_path_names, is_not_found, modified_at_millis, open_when_free, oversize_error,
    read_editable_bytes, wait_while_in_use,
};
use crate::content::fingerprint;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskFileStat {
    pub byte_len: u64,
    pub modified_nanos: Option<u128>,
    pub identity: [u8; 24],
}

pub(crate) struct TrustedDiskHint<'a> {
    pub(crate) stat: DiskFileStat,
    pub(crate) version: &'a DocumentVersion,
    pub(crate) line_ending: &'a str,
    pub(crate) encoding: TextEncoding,
}

pub(crate) enum ConditionalDiskRead {
    Unchanged {
        version: DocumentVersion,
        line_ending: String,
        encoding: TextEncoding,
        stat: DiskFileStat,
    },
    Changed(DiskDocument, DiskFileStat),
    Deleted,
}

pub(crate) enum PreSwapCheck {
    Ready { permissions: fs::Permissions },
    Unchanged(DiskFileStat),
    Conflict(Option<DiskDocument>),
}

pub(crate) fn stat_from_metadata(file: &File, metadata: &fs::Metadata) -> AppResult<DiskFileStat> {
    let identity = leaf_identity(file, metadata)?.stable_bytes();
    Ok(DiskFileStat {
        byte_len: metadata.len(),
        modified_nanos: modified_at_nanos(metadata),
        identity,
    })
}

pub(crate) fn stat_disk_document(
    workspace: &Workspace,
    path: &str,
) -> AppResult<Option<DiskFileStat>> {
    let file = match open_when_free(workspace.root(), workspace.root_identity(), path, None) {
        Ok(file) => file,
        Err(error) if is_not_found(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(AppError::InvalidRequest(
            "resource is not a regular file".into(),
        ));
    }
    Ok(Some(stat_from_metadata(&file, &metadata)?))
}

/// Opens the file once and either proves it unchanged (0 bytes hashed when a
/// caller-verified `trusted` stat matches, or 1 single-handle fingerprint pass
/// otherwise), decodes the updated document from the same handle, or reports `Deleted`.
pub(crate) fn read_disk_document_if_changed(
    workspace: &Workspace,
    path: &str,
    known_base: Option<&DocumentVersion>,
    trusted: Option<TrustedDiskHint<'_>>,
) -> AppResult<ConditionalDiskRead> {
    wait_while_in_use(|| {
        let (root, identity) = (workspace.root(), workspace.root_identity());
        let file = match sage_workspace::open_workspace_text_file(root, identity, path, None) {
            Ok(file) => file,
            Err(error) if is_not_found(&error) => return Ok(ConditionalDiskRead::Deleted),
            Err(error) => return Err(error),
        };
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(AppError::InvalidRequest(
                "resource is not a regular file".into(),
            ));
        }
        if metadata.len() > MAX_EDITABLE_BYTES {
            return Err(oversize_error());
        }
        let stat = stat_from_metadata(&file, &metadata)?;
        if let Some(hint) = &trusted
            && hint.stat == stat
            && known_base.is_some_and(|known| {
                known.fingerprint == hint.version.fingerprint
                    && known.byte_len == hint.version.byte_len
            })
        {
            return Ok(ConditionalDiskRead::Unchanged {
                version: hint.version.clone(),
                line_ending: hint.line_ending.to_owned(),
                encoding: hint.encoding,
                stat,
            });
        }
        let bytes = read_editable_bytes(&file)?;
        let byte_len = bytes.len() as u64;
        let disk_fp = fingerprint(&bytes);
        if known_base
            .is_some_and(|known| known.fingerprint == disk_fp && known.byte_len == byte_len)
        {
            let (line_ending, encoding) = if let Some(hint) = &trusted
                && hint.version.fingerprint == disk_fp
            {
                (hint.line_ending.to_owned(), hint.encoding)
            } else {
                let (raw_content, encoding) = decode_text(bytes)?;
                (detect_line_ending(&raw_content).to_owned(), encoding)
            };
            return Ok(ConditionalDiskRead::Unchanged {
                version: DocumentVersion {
                    fingerprint: disk_fp,
                    byte_len,
                    modified_at: modified_at_millis(&metadata),
                },
                line_ending,
                encoding,
                stat,
            });
        }
        let doc = disk_document_from_bytes_with_fp(&metadata, bytes, disk_fp)?;
        Ok(ConditionalDiskRead::Changed(doc, stat))
    })
}

impl HeldParent {
    pub(crate) fn read_pre_swap(
        &self,
        name: &str,
        expected_base: &str,
        written_fingerprint: &str,
    ) -> AppResult<PreSwapCheck> {
        wait_while_in_use(|| {
            let file = match self.open_file(name) {
                Ok(file) => file,
                Err(error) if is_not_found(&error) => return Ok(PreSwapCheck::Conflict(None)),
                Err(error) => return Err(error),
            };
            let metadata = file.metadata()?;
            if !metadata.is_file() {
                return Err(AppError::InvalidRequest(
                    "resource is not a regular file".into(),
                ));
            }
            if metadata.len() > MAX_EDITABLE_BYTES {
                return Err(oversize_error());
            }
            let stat = stat_from_metadata(&file, &metadata)?;
            let bytes = read_editable_bytes(&file)?;
            let disk_fp = fingerprint(&bytes);
            if disk_fp != expected_base {
                let disk = disk_document_from_bytes(&metadata, bytes)?;
                return Ok(PreSwapCheck::Conflict(Some(disk)));
            }
            if disk_fp == written_fingerprint {
                return Ok(PreSwapCheck::Unchanged(stat));
            }
            Ok(PreSwapCheck::Ready {
                permissions: metadata.permissions(),
            })
        })
    }

    pub(crate) fn stat_entry(
        &self,
        name: &str,
    ) -> AppResult<Option<(RootIdentity, u64, Option<u128>)>> {
        let file = match self.open_file(name) {
            Ok(file) => file,
            Err(error) if is_not_found(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        let metadata = file.metadata()?;
        let identity = leaf_identity(&file, &metadata)?;
        Ok(Some((
            identity,
            metadata.len(),
            modified_at_nanos(&metadata),
        )))
    }

    pub(crate) fn write_temporary_file(
        &self,
        temp_name: &str,
        permissions: fs::Permissions,
        content: &[u8],
    ) -> AppResult<RootIdentity> {
        let mut file = self.create_new(temp_name)?;
        let identity = leaf_identity(&file, &file.metadata()?)?;
        write_chunked(&mut file, content)?;
        file.set_permissions(permissions)?;
        file.sync_all()?;
        Ok(identity)
    }

    pub(crate) fn verify_swap_stat(
        &self,
        workspace: &Workspace,
        parent_path: &str,
        full_path: &str,
        file_name: &str,
        installed: RootIdentity,
        expected_len: u64,
    ) -> AppResult<(Option<u64>, DiskFileStat)> {
        let file = self.open_file(file_name)?;
        let metadata = file.metadata()?;
        let identity = leaf_identity(&file, &metadata)?;
        if identity != installed || metadata.len() != expected_len {
            return Err(AppError::InvalidRequest(
                "the saved file was replaced".into(),
            ));
        }
        self.ensure_named_by(workspace, parent_path)?;
        ensure_path_names(workspace, full_path, installed)?;
        Ok((
            modified_at_millis(&metadata),
            DiskFileStat {
                byte_len: metadata.len(),
                modified_nanos: modified_at_nanos(&metadata),
                identity: identity.stable_bytes(),
            },
        ))
    }

    pub(crate) fn create_document(
        &self,
        name: &str,
        temp_name: &str,
        content: &[u8],
    ) -> AppResult<bool> {
        let mut file = self.create_new_document(temp_name)?;
        write_chunked(&mut file, content)?;
        file.sync_all()?;
        drop(file);
        self.rename_new(temp_name, name)
    }
}

fn write_chunked(file: &mut File, content: &[u8]) -> AppResult<()> {
    for chunk in content.chunks(64 * 1024) {
        file.write_all(chunk)?;
    }
    Ok(())
}

fn modified_at_nanos(metadata: &fs::Metadata) -> Option<u128> {
    metadata
        .modified()
        .ok()
        .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos())
}
