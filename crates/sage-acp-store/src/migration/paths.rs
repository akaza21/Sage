use std::path::{Path, PathBuf};

use sage_core::error::{AppError, AppResult};

use super::invalid;

#[derive(Debug, Clone)]
pub(super) struct MigrationPaths {
    pub(super) live: PathBuf,
    pub(super) live_wal: PathBuf,
    pub(super) live_shm: PathBuf,
    pub(super) backup_stage: PathBuf,
    pub(super) backup_journal: PathBuf,
    pub(super) backup_build_intent: PathBuf,
    pub(super) backup_stage_owner: PathBuf,
    pub(super) backup_final: PathBuf,
    pub(super) manifest_stage: PathBuf,
    pub(super) manifest_final: PathBuf,
    pub(super) replacement_stage: PathBuf,
    pub(super) replacement_journal: PathBuf,
    pub(super) replacement_build_intent: PathBuf,
    pub(super) replacement_stage_owner: PathBuf,
    pub(super) replacement_manifest: PathBuf,
    pub(super) retired_live: PathBuf,
    pub(super) retired_wal: PathBuf,
    pub(super) retired_shm: PathBuf,
    pub(super) probe_main: PathBuf,
    pub(super) probe_wal: PathBuf,
    pub(super) probe_shm: PathBuf,
    pub(super) probe_manifest: PathBuf,
}

/// A database Sage is building, and the files that show it belongs to this build.
#[derive(Clone, Copy)]
pub(super) struct StagePaths<'a> {
    pub(super) stage: &'a Path,
    pub(super) journal: &'a Path,
    pub(super) owner: &'a Path,
}

impl StagePaths<'_> {
    pub(super) fn any_exists(self) -> bool {
        self.stage.exists() || self.journal.exists() || self.owner.exists()
    }
}

impl MigrationPaths {
    pub(super) fn new(live: &Path) -> AppResult<Self> {
        let Some(parent) = live.parent() else {
            return invalid("Sage database path has no parent directory");
        };
        if live.file_name() != Some("sage.db".as_ref()) {
            return invalid("schema migration is admitted only for the canonical sage.db filename");
        }
        if !live.is_absolute() {
            return invalid("schema migration requires an absolute Sage database path");
        }
        let paths = Self {
            live: live.to_path_buf(),
            live_wal: parent.join("sage.db-wal"),
            live_shm: parent.join("sage.db-shm"),
            backup_stage: parent.join("sage.pre-v5.db.stage"),
            backup_journal: parent.join("sage.pre-v5.db.stage-journal"),
            backup_build_intent: parent.join("sage.pre-v5.build-intent.json"),
            backup_stage_owner: parent.join("sage.pre-v5.stage-owner.json"),
            backup_final: parent.join("sage.pre-v5.db"),
            manifest_stage: parent.join("sage.pre-v5.manifest.json.stage"),
            manifest_final: parent.join("sage.pre-v5.manifest.json"),
            replacement_stage: parent.join("sage.v5.db.stage"),
            replacement_journal: parent.join("sage.v5.db.stage-journal"),
            replacement_build_intent: parent.join("sage.v5.build-intent.json"),
            replacement_stage_owner: parent.join("sage.v5.stage-owner.json"),
            replacement_manifest: parent.join("sage.v5.manifest.json.stage"),
            retired_live: parent.join("sage.v4.db.retired"),
            retired_wal: parent.join("sage.v4.db-wal.retired"),
            retired_shm: parent.join("sage.v4.db-shm.retired"),
            probe_main: parent.join("sage.migration-probe.db"),
            probe_wal: parent.join("sage.migration-probe.db-wal"),
            probe_shm: parent.join("sage.migration-probe.db-shm"),
            probe_manifest: parent.join("sage.migration-probe.manifest.json"),
        };
        paths.validate_containment()?;
        Ok(paths)
    }

    /// The same places, with the names of the backup made before version 18.
    pub(super) fn before_v18(&self) -> Self {
        let parent = self.parent();
        Self {
            backup_stage: parent.join("sage.pre-v18.db.stage"),
            backup_journal: parent.join("sage.pre-v18.db.stage-journal"),
            backup_build_intent: parent.join("sage.pre-v18.build-intent.json"),
            backup_stage_owner: parent.join("sage.pre-v18.stage-owner.json"),
            backup_final: parent.join("sage.pre-v18.db"),
            manifest_stage: parent.join("sage.pre-v18.manifest.json.stage"),
            manifest_final: parent.join("sage.pre-v18.manifest.json"),
            ..self.clone()
        }
    }

    pub(super) fn parent(&self) -> &Path {
        self.live
            .parent()
            .expect("validated migration path has a parent")
    }

    pub(super) fn backup_build(&self) -> StagePaths<'_> {
        StagePaths {
            stage: &self.backup_stage,
            journal: &self.backup_journal,
            owner: &self.backup_stage_owner,
        }
    }

    pub(super) fn replacement_build(&self) -> StagePaths<'_> {
        StagePaths {
            stage: &self.replacement_stage,
            journal: &self.replacement_journal,
            owner: &self.replacement_stage_owner,
        }
    }

    pub(super) fn has_replacement_artifact(&self) -> bool {
        self.replacement_artifacts()
            .iter()
            .any(|path| path.exists())
    }

    pub(super) fn has_backup_artifact(&self) -> bool {
        self.backup_artifacts().iter().any(|path| path.exists())
    }

    pub(super) fn has_retired(&self) -> bool {
        self.retired_live.exists() || self.retired_wal.exists() || self.retired_shm.exists()
    }

    fn replacement_artifacts(&self) -> [&PathBuf; 8] {
        [
            &self.replacement_stage,
            &self.replacement_journal,
            &self.replacement_build_intent,
            &self.replacement_stage_owner,
            &self.replacement_manifest,
            &self.retired_live,
            &self.retired_wal,
            &self.retired_shm,
        ]
    }

    fn backup_artifacts(&self) -> [&PathBuf; 7] {
        [
            &self.backup_stage,
            &self.backup_journal,
            &self.backup_build_intent,
            &self.backup_stage_owner,
            &self.backup_final,
            &self.manifest_stage,
            &self.manifest_final,
        ]
    }

    pub(super) fn validate_containment(&self) -> AppResult<()> {
        let parent = self.parent();
        if !std::fs::symlink_metadata(parent)?.is_dir() {
            return invalid("Sage migration parent is not a directory");
        }
        sage_core::files::reject_path_alias(parent)?;
        for path in [
            &self.live,
            &self.live_wal,
            &self.live_shm,
            &self.probe_main,
            &self.probe_wal,
            &self.probe_shm,
            &self.probe_manifest,
        ]
        .into_iter()
        .chain(self.backup_artifacts())
        .chain(self.replacement_artifacts())
        {
            if path.parent() != Some(parent) {
                return invalid("migration artifact escaped the live database directory");
            }
            sage_core::files::reject_path_alias(path)?;
        }
        Ok(())
    }
}

pub(super) fn file_name(path: &Path) -> AppResult<&str> {
    path.file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| AppError::InvalidRequest("migration artifact filename is not UTF-8".into()))
}

pub(super) fn with_suffix(path: &Path, suffix: &str) -> AppResult<PathBuf> {
    Ok(path.with_file_name(format!("{}{suffix}", file_name(path)?)))
}
