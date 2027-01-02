//! Phase 2 cancellable, bounded, symlink-safe filesystem storage inventory (#1425).
//!
//! Measures external profile storage buckets off the UI thread without ever
//! following symlinks or mutating any files: artifact mirrors, artifact media
//! blobs, prompt image artifacts, migration backups/quarantines, browser data,
//! and voice downloads (including an optional shared voice folder).

mod walk;

use std::{
    fs,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use sage_core::error::AppResult;
use sage_db::database::Database;

use self::walk::BoundedWalker;
use crate::storage_headroom::StorageHeadroomSnapshot;

/// Matches `AGENTS.md` workspace walk bound so scans always fail closed.
pub const MAX_INVENTORY_ENTRIES: usize = 200_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StorageMeasurement {
    Measured { bytes: u64, files: u64 },
    Pending,
    Unavailable(String),
    Cancelled,
}

impl StorageMeasurement {
    pub fn bytes(&self) -> Option<u64> {
        match self {
            Self::Measured { bytes, .. } => Some(*bytes),
            Self::Pending | Self::Unavailable(_) | Self::Cancelled => None,
        }
    }

    pub fn is_measured(&self) -> bool {
        matches!(self, Self::Measured { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalStorageBreakdown {
    pub artifact_mirrors: StorageMeasurement,
    pub artifact_media_blobs: StorageMeasurement,
    pub prompt_image_artifacts: StorageMeasurement,
    pub migration_backups: StorageMeasurement,
    pub browser_data: StorageMeasurement,
    pub voice_downloads: StorageMeasurement,
    pub total_measured_bytes: u64,
    pub entries_visited: usize,
    pub cancelled: bool,
    pub truncated_by_entry_cap: bool,
}

impl ExternalStorageBreakdown {
    pub fn pending() -> Self {
        Self {
            artifact_mirrors: StorageMeasurement::Pending,
            artifact_media_blobs: StorageMeasurement::Pending,
            prompt_image_artifacts: StorageMeasurement::Pending,
            migration_backups: StorageMeasurement::Pending,
            browser_data: StorageMeasurement::Pending,
            voice_downloads: StorageMeasurement::Pending,
            total_measured_bytes: 0,
            entries_visited: 0,
            cancelled: false,
            truncated_by_entry_cap: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageInventorySnapshot {
    pub headroom: StorageHeadroomSnapshot,
    pub external: ExternalStorageBreakdown,
}

impl StorageInventorySnapshot {
    pub fn phase1(headroom: StorageHeadroomSnapshot) -> Self {
        Self {
            headroom,
            external: ExternalStorageBreakdown::pending(),
        }
    }

    pub fn with_external(mut self, external: ExternalStorageBreakdown) -> Self {
        self.external = external;
        self
    }
}

#[derive(Debug, Clone, Copy)]
pub struct StorageInventoryOptions<'a> {
    pub shared_voice_folder: Option<&'a Path>,
    pub max_entries: usize,
}

impl Default for StorageInventoryOptions<'_> {
    fn default() -> Self {
        Self {
            shared_voice_folder: None,
            max_entries: MAX_INVENTORY_ENTRIES,
        }
    }
}

/// Scans external profile directories for `database` using bounded cooperative
/// cancellation and strict non-symlink traversal (#1425).
pub fn scan_external_storage_for_database(
    database: &Database,
    shared_voice_folder: Option<&Path>,
    cancel: &AtomicBool,
) -> AppResult<ExternalStorageBreakdown> {
    let profile_dir = database.profile_directory()?;
    Ok(scan_external_storage(
        profile_dir,
        StorageInventoryOptions {
            shared_voice_folder,
            max_entries: MAX_INVENTORY_ENTRIES,
        },
        cancel,
    ))
}

/// Phase 2 bounded, cancellable, symlink-safe external storage inventory for
/// `<profile_dir>` (and optional external `shared_voice_folder`).
pub fn scan_external_storage(
    profile_dir: &Path,
    options: StorageInventoryOptions<'_>,
    cancel: &AtomicBool,
) -> ExternalStorageBreakdown {
    if cancel.load(Ordering::Acquire) {
        return cancelled_breakdown(0, false);
    }
    let Ok(profile_meta) = fs::symlink_metadata(profile_dir) else {
        return unavailable_breakdown("Profile directory is unavailable");
    };
    if profile_meta.file_type().is_symlink() || !profile_meta.is_dir() {
        return unavailable_breakdown("Profile directory is not a regular directory");
    }

    let mut walker =
        BoundedWalker::new(options.max_entries.clamp(1, MAX_INVENTORY_ENTRIES), cancel);
    let artifacts_root = profile_dir.join("artifacts");
    let blobs_dir = artifacts_root.join("blobs");

    let artifact_media_blobs = walker.measure_optional_dir(&blobs_dir, None);
    let artifact_mirrors = walker.measure_optional_dir(&artifacts_root, Some(&blobs_dir));
    let prompt_image_artifacts =
        walker.measure_optional_dir(&profile_dir.join("image-artifacts"), None);
    let migration_backups = walker.measure_backup_entries(profile_dir);
    let browser_data = measure_browser_data(&mut walker, profile_dir);
    let voice_downloads =
        measure_voice_downloads(&mut walker, profile_dir, options.shared_voice_folder);

    let total_measured_bytes = [
        &artifact_mirrors,
        &artifact_media_blobs,
        &prompt_image_artifacts,
        &migration_backups,
        &browser_data,
        &voice_downloads,
    ]
    .into_iter()
    .filter_map(StorageMeasurement::bytes)
    .fold(0u64, u64::saturating_add);

    ExternalStorageBreakdown {
        artifact_mirrors,
        artifact_media_blobs,
        prompt_image_artifacts,
        migration_backups,
        browser_data,
        voice_downloads,
        total_measured_bytes,
        entries_visited: walker.visited,
        cancelled: walker.cancelled,
        truncated_by_entry_cap: walker.truncated,
    }
}

fn measure_browser_data(walker: &mut BoundedWalker<'_>, profile_dir: &Path) -> StorageMeasurement {
    let mut parts = Vec::with_capacity(6);
    parts.push(walker.measure_optional_dir(&profile_dir.join("browser-profile"), None));
    parts.push(walker.measure_optional_dir(&profile_dir.join("passwords"), None));
    for db_name in [
        "browsing-history.db",
        "browser-credentials.db",
        crate::PINNED_APPS_FILE_NAME,
    ] {
        parts.push(walker.measure_sqlite_family(&profile_dir.join(db_name)));
    }
    combine_measurements(parts)
}

fn measure_voice_downloads(
    walker: &mut BoundedWalker<'_>,
    profile_dir: &Path,
    shared_voice_folder: Option<&Path>,
) -> StorageMeasurement {
    let local_voice = profile_dir.join("voice");
    let local = walker.measure_optional_dir(&local_voice, None);
    let Some(shared) = shared_voice_folder else {
        return local;
    };
    let same_dir = match (fs::canonicalize(&local_voice), fs::canonicalize(shared)) {
        (Ok(a), Ok(b)) => a == b,
        _ => local_voice == shared,
    };
    if same_dir {
        return local;
    }
    let extra = walker.measure_configured_dir(shared);
    combine_measurements(vec![local, extra])
}

fn combine_measurements(parts: Vec<StorageMeasurement>) -> StorageMeasurement {
    let mut total_bytes = 0u64;
    let mut total_files = 0u64;
    let mut unavailable = None;
    for part in parts {
        match part {
            StorageMeasurement::Cancelled => return StorageMeasurement::Cancelled,
            StorageMeasurement::Pending => return StorageMeasurement::Pending,
            StorageMeasurement::Unavailable(reason) => {
                if unavailable.is_none() {
                    unavailable = Some(reason);
                }
            }
            StorageMeasurement::Measured { bytes, files } => {
                total_bytes = total_bytes.saturating_add(bytes);
                total_files = total_files.saturating_add(files);
            }
        }
    }
    if let Some(reason) = unavailable {
        StorageMeasurement::Unavailable(reason)
    } else {
        StorageMeasurement::Measured {
            bytes: total_bytes,
            files: total_files,
        }
    }
}

fn cancelled_breakdown(entries_visited: usize, truncated: bool) -> ExternalStorageBreakdown {
    ExternalStorageBreakdown {
        artifact_mirrors: StorageMeasurement::Cancelled,
        artifact_media_blobs: StorageMeasurement::Cancelled,
        prompt_image_artifacts: StorageMeasurement::Cancelled,
        migration_backups: StorageMeasurement::Cancelled,
        browser_data: StorageMeasurement::Cancelled,
        voice_downloads: StorageMeasurement::Cancelled,
        total_measured_bytes: 0,
        entries_visited,
        cancelled: true,
        truncated_by_entry_cap: truncated,
    }
}

fn unavailable_breakdown(reason: &str) -> ExternalStorageBreakdown {
    let u = || StorageMeasurement::Unavailable(reason.to_owned());
    ExternalStorageBreakdown {
        artifact_mirrors: u(),
        artifact_media_blobs: u(),
        prompt_image_artifacts: u(),
        migration_backups: u(),
        browser_data: u(),
        voice_downloads: u(),
        total_measured_bytes: 0,
        entries_visited: 0,
        cancelled: false,
        truncated_by_entry_cap: false,
    }
}
