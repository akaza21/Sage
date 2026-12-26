use std::path::Path;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use sage_core::error::{AppError, AppResult};

use super::{
    fingerprint::{DatabaseFingerprint, FileFingerprint},
    invalid,
    limits::MANIFEST_BYTES,
    platform::{NativeFileIdentity, write_bounded_create_new},
};
use sage_core::files::{open_read_no_follow, reject_path_alias};

/// Its only version. A manifest of another version is not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub(super) struct ManifestVersion;

impl From<ManifestVersion> for u32 {
    fn from(_: ManifestVersion) -> Self {
        1
    }
}

impl TryFrom<u32> for ManifestVersion {
    type Error = &'static str;

    fn try_from(version: u32) -> Result<Self, Self::Error> {
        (version == 1)
            .then_some(Self)
            .ok_or("unsupported migration manifest version")
    }
}

/// Its only name. A manifest of another application is not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum AppIdentity {
    #[serde(rename = "sage-ade-0006a-schema-005-v1")]
    Sage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SourceSet {
    pub(super) database: DatabaseFingerprint,
    pub(super) main: FileFingerprint,
    pub(super) wal: FileFingerprint,
    pub(super) shm: FileFingerprint,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct BackupSource {
    pub(super) database: DatabaseFingerprint,
    pub(super) main: FileFingerprint,
    pub(super) wal: FileFingerprint,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct BackupManifest {
    pub(super) schema_version: ManifestVersion,
    pub(super) app_identity: AppIdentity,
    pub(super) source: BackupSource,
    pub(super) backup: FileFingerprint,
    pub(super) backup_database: DatabaseFingerprint,
    pub(super) created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ReplacementBuildIntent {
    pub(super) schema_version: ManifestVersion,
    pub(super) app_identity: AppIdentity,
    pub(super) source_database: DatabaseFingerprint,
    pub(super) backup: FileFingerprint,
    pub(super) backup_database: DatabaseFingerprint,
    pub(super) replacement_stage_name: String,
    pub(super) replacement_manifest_name: String,
    pub(super) nonce: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct BackupBuildIntent {
    pub(super) schema_version: ManifestVersion,
    pub(super) app_identity: AppIdentity,
    pub(super) source_database: DatabaseFingerprint,
    pub(super) backup_stage_name: String,
    pub(super) backup_journal_name: String,
    pub(super) nonce: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct StageOwner {
    pub(super) schema_version: ManifestVersion,
    pub(super) app_identity: AppIdentity,
    pub(super) nonce: Uuid,
    pub(super) stage_name: String,
    pub(super) journal_name: String,
    pub(super) stage_native_identity: NativeFileIdentity,
    pub(super) journal_native_identity: NativeFileIdentity,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ReplacementManifest {
    pub(super) schema_version: ManifestVersion,
    pub(super) app_identity: AppIdentity,
    pub(super) source_before_checkpoint: BackupSource,
    pub(super) source_after_checkpoint: SourceSet,
    pub(super) backup: FileFingerprint,
    pub(super) replacement: FileFingerprint,
    pub(super) replacement_database: DatabaseFingerprint,
}

pub(super) fn write_stage<T: Serialize>(path: &Path, value: &T) -> AppResult<()> {
    if path.exists() {
        return invalid("migration manifest stage already exists");
    }
    let mut bytes =
        serde_json::to_vec(value).map_err(|error| AppError::InvalidRequest(error.to_string()))?;
    bytes.push(b'\n');
    write_bounded_create_new(path, &bytes, MANIFEST_BYTES)
}

pub(super) fn read<T: for<'de> Deserialize<'de>>(path: &Path) -> AppResult<T> {
    reject_path_alias(path)?;
    let file = open_read_no_follow(path)?;
    let bytes = sage_core::bounded_read::read_capped(file, MANIFEST_BYTES)?
        .ok_or_else(|| AppError::ResourceLimit("migration manifest exceeds 64 KiB".into()))?;
    serde_json::from_slice(&bytes).map_err(|error| AppError::InvalidRequest(error.to_string()))
}
