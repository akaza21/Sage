use std::path::PathBuf;

use sage_core::error::{AppError, AppResult};
use sage_db::database::Database;
use sage_domain::{
    file_operations::{TrashProjectResourceRequest, TrashResourceKind},
    resource::ResourceRef,
};
use sage_workbench_store::file_operations::trash::{
    TrashIntentRecord, clear_trash_intent, load_trash_intent, load_trash_root,
    persist_trash_intent, settle_trash_recovery,
};
use sage_workspace::{
    MAX_DIRECTORY_ENTRIES,
    resource_trash::{ResourceTrashIdentity, TRASH_NAME},
    root_identity_path,
};
use sha2::{Digest, Sha256};

use super::{MAX_JAVASCRIPT_SAFE_INTEGER, parent_resource};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PendingTrashIntent {
    pub(super) project_id: String,
    pub(super) project_generation: u64,
    pub(super) transition_epoch: u64,
    pub(super) source: ResourceRef,
    pub(super) parent: ResourceRef,
    pub(super) kind: TrashResourceKind,
    root_identity: [u8; 24],
    parent_identity: [u8; 24],
    source_identity: [u8; 24],
    digest: String,
}

pub(crate) struct StartupTrashRecovery {
    pub(crate) transition_epoch: u64,
    pub(crate) notice: String,
}

impl PendingTrashIntent {
    pub(super) fn new(
        request: &TrashProjectResourceRequest,
        identity: ResourceTrashIdentity,
    ) -> Self {
        let parent = parent_resource(&request.source);
        let (root_identity, parent_identity, source_identity) = identity.component_bytes();
        let mut pending = Self {
            project_id: request.project_id.clone(),
            project_generation: request.project_generation,
            transition_epoch: request.expected_transition_epoch,
            source: request.source.clone(),
            parent,
            kind: request.kind,
            root_identity,
            parent_identity,
            source_identity,
            digest: String::new(),
        };
        pending.digest = pending.calculate_digest();
        pending
    }

    pub(super) fn digest(&self) -> &str {
        &self.digest
    }

    fn calculate_digest(&self) -> String {
        let mut hash = Sha256::new();
        for value in [
            self.project_id.as_bytes(),
            self.source.root_id.as_bytes(),
            self.source.relative_path.as_bytes(),
            self.parent.relative_path.as_bytes(),
            kind_text(self.kind).as_bytes(),
        ] {
            hash.update((value.len() as u64).to_be_bytes());
            hash.update(value);
        }
        hash.update(self.project_generation.to_be_bytes());
        hash.update(self.transition_epoch.to_be_bytes());
        hash.update(self.root_identity);
        hash.update(self.parent_identity);
        hash.update(self.source_identity);
        format!("{:x}", hash.finalize())
    }

    fn validate(&self) -> AppResult<()> {
        if self.project_id.is_empty()
            || self.source.root_id.is_empty()
            || self.source.relative_path.is_empty()
            || self.parent.root_id != self.source.root_id
            || self.parent != parent_resource(&self.source)
            || self.project_generation > MAX_JAVASCRIPT_SAFE_INTEGER
            || self.transition_epoch >= MAX_JAVASCRIPT_SAFE_INTEGER
            || self.digest != self.calculate_digest()
        {
            return Err(AppError::InvalidRequest(format!(
                "pending {TRASH_NAME} intent is corrupt"
            )));
        }
        sage_workspace::validate_contract_path(&self.source.relative_path, false)?;
        sage_workspace::validate_contract_path(&self.parent.relative_path, true)
    }

    fn to_record(&self) -> TrashIntentRecord {
        TrashIntentRecord {
            project_id: self.project_id.clone(),
            project_generation: self.project_generation as i64,
            transition_epoch: self.transition_epoch as i64,
            root_id: self.source.root_id.clone(),
            source_relative_path: self.source.relative_path.clone(),
            parent_relative_path: self.parent.relative_path.clone(),
            kind: kind_text(self.kind).to_owned(),
            root_identity: self.root_identity.to_vec(),
            parent_identity: self.parent_identity.to_vec(),
            source_identity: self.source_identity.to_vec(),
            identity_digest: self.digest.clone(),
        }
    }
}

pub(super) fn persist(database: &Database, pending: &PendingTrashIntent) -> AppResult<()> {
    pending.validate()?;
    persist_trash_intent(database, &pending.to_record())
}

pub(super) fn clear(database: &Database, pending: &PendingTrashIntent) -> AppResult<()> {
    clear_trash_intent(database, &pending.digest)
}

pub(crate) fn recover_at_startup(database: &Database) -> AppResult<Option<StartupTrashRecovery>> {
    let Some(pending) = load(database)? else {
        return Ok(None);
    };
    let observation = load_trash_root(database, &pending.project_id, &pending.source.root_id)
        .and_then(|root| observe_filesystem(&root.absolute_path, &pending));
    let confirmed_absent = observation
        .as_ref()
        .is_ok_and(|observed| observed.authority_matches && observed.source_absent);
    let unchanged = observation
        .as_ref()
        .is_ok_and(|observed| observed.authority_matches && observed.source_matches);

    settle_trash_recovery(
        database,
        &pending.project_id,
        &pending.source,
        &pending.parent,
        &pending.digest,
        confirmed_absent,
    )?;

    let detail = if confirmed_absent {
        "the source is absent and the durable Explorer selection was repaired"
    } else if unchanged {
        "the exact source remains present, so no Explorer resource was removed"
    } else {
        "filesystem identity could not be confirmed, so no replacement resource was modified"
    };
    Ok(Some(StartupTrashRecovery {
        transition_epoch: pending.transition_epoch + 1,
        notice: format!(
            "A pending {TRASH_NAME} operation was recovered as EffectUnknown after restart; {detail}."
        ),
    }))
}

pub(super) fn load(database: &Database) -> AppResult<Option<PendingTrashIntent>> {
    let Some(row) = load_trash_intent(database)? else {
        return Ok(None);
    };
    let pending = PendingTrashIntent {
        project_id: row.project_id,
        project_generation: nonnegative(row.project_generation)?,
        transition_epoch: nonnegative(row.transition_epoch)?,
        source: ResourceRef {
            root_id: row.root_id.clone(),
            relative_path: row.source_relative_path,
        },
        parent: ResourceRef {
            root_id: row.root_id,
            relative_path: row.parent_relative_path,
        },
        kind: parse_kind(&row.kind)?,
        root_identity: identity_array(row.root_identity)?,
        parent_identity: identity_array(row.parent_identity)?,
        source_identity: identity_array(row.source_identity)?,
        digest: row.identity_digest,
    };
    pending.validate()?;
    Ok(Some(pending))
}

struct FilesystemObservation {
    authority_matches: bool,
    source_absent: bool,
    source_matches: bool,
}

fn observe_filesystem(
    root: &std::path::Path,
    pending: &PendingTrashIntent,
) -> AppResult<FilesystemObservation> {
    let parent = join_relative(root, &pending.parent.relative_path);
    let source = join_relative(root, &pending.source.relative_path);
    let root_matches = root_identity_path(root)?.stable_bytes() == pending.root_identity;
    let parent_before = root_identity_path(&parent)?.stable_bytes();
    match std::fs::symlink_metadata(&source) {
        Ok(metadata) => {
            let source_matches = if metadata_is_alias(&metadata) {
                false
            } else {
                let kind_matches = match pending.kind {
                    TrashResourceKind::File => metadata.is_file(),
                    TrashResourceKind::EmptyFolder => metadata.is_dir(),
                };
                kind_matches
                    && root_identity_path(&source)?.stable_bytes() == pending.source_identity
            };
            let parent_after = root_identity_path(&parent)?.stable_bytes();
            Ok(FilesystemObservation {
                authority_matches: root_matches
                    && parent_before == pending.parent_identity
                    && parent_after == pending.parent_identity,
                source_absent: false,
                source_matches,
            })
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let source_name = source.file_name().ok_or_else(|| {
                AppError::InvalidRequest(format!("pending {TRASH_NAME} source has no filename"))
            })?;
            let mut count = 0_usize;
            let mut source_seen = false;
            for entry in std::fs::read_dir(&parent)? {
                let entry = entry?;
                count += 1;
                if count > MAX_DIRECTORY_ENTRIES {
                    return Err(AppError::ResourceLimit(format!(
                        "pending {TRASH_NAME} parent exceeds the bounded recovery scan"
                    )));
                }
                if entry.file_name() == source_name {
                    source_seen = true;
                }
            }
            let still_absent = match std::fs::symlink_metadata(&source) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
                Ok(_) => false,
                Err(error) => return Err(error.into()),
            };
            let parent_after = root_identity_path(&parent)?.stable_bytes();
            Ok(FilesystemObservation {
                authority_matches: root_matches
                    && parent_before == pending.parent_identity
                    && parent_after == pending.parent_identity,
                source_absent: !source_seen && still_absent,
                source_matches: false,
            })
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(windows)]
fn metadata_is_alias(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn metadata_is_alias(metadata: &std::fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

fn join_relative(root: &std::path::Path, relative: &str) -> PathBuf {
    if relative.is_empty() {
        root.to_owned()
    } else {
        root.join(relative)
    }
}

fn identity_array(bytes: Vec<u8>) -> AppResult<[u8; 24]> {
    bytes.try_into().map_err(|_| {
        AppError::InvalidRequest(format!("pending {TRASH_NAME} identity length is corrupt"))
    })
}

fn nonnegative(value: i64) -> AppResult<u64> {
    u64::try_from(value)
        .map_err(|_| AppError::InvalidRequest(format!("pending {TRASH_NAME} counter is corrupt")))
}

fn kind_text(kind: TrashResourceKind) -> &'static str {
    match kind {
        TrashResourceKind::File => "file",
        TrashResourceKind::EmptyFolder => "emptyFolder",
    }
}

fn parse_kind(value: &str) -> AppResult<TrashResourceKind> {
    match value {
        "file" => Ok(TrashResourceKind::File),
        "emptyFolder" => Ok(TrashResourceKind::EmptyFolder),
        _ => Err(AppError::InvalidRequest(format!(
            "pending {TRASH_NAME} kind is corrupt"
        ))),
    }
}
