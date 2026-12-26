use sage_core::error::AppResult;
use uuid::Uuid;

use super::{
    invalid,
    manifest::{AppIdentity, ManifestVersion, StageOwner, read, write_stage},
    paths::{StagePaths, file_name},
    platform::{
        SqlitePathAnchor, anchor_existing_sqlite, create_sqlite_stage, delete_file_with_identity,
    },
};
use sage_core::files::remove_synced;

pub(super) struct BoundStage {
    pub(super) stage: SqlitePathAnchor,
    journal: Option<SqlitePathAnchor>,
}

impl BoundStage {
    pub(super) fn retire_journal(self, paths: StagePaths<'_>) -> AppResult<()> {
        if let Some(anchor) = self.journal {
            anchor.verify_path(paths.journal)?;
            let identity = anchor.identity().clone();
            drop(anchor);
            delete_file_with_identity(paths.journal, &identity)?;
        }
        self.stage.verify_path(paths.stage)
    }
}

pub(super) fn create_bound_stage(paths: StagePaths<'_>, nonce: Uuid) -> AppResult<BoundStage> {
    if paths.any_exists() {
        return invalid("stage ownership cannot begin over existing artifacts");
    }
    let stage = create_sqlite_stage(paths.stage)?;
    let journal = create_sqlite_stage(paths.journal)?;
    let owner = StageOwner {
        schema_version: ManifestVersion,
        app_identity: AppIdentity::Sage,
        nonce,
        stage_name: file_name(paths.stage)?.into(),
        journal_name: file_name(paths.journal)?.into(),
        stage_native_identity: stage.identity().clone(),
        journal_native_identity: journal.identity().clone(),
    };
    write_stage(paths.owner, &owner)?;
    stage.verify_path(paths.stage)?;
    journal.verify_path(paths.journal)?;
    Ok(BoundStage {
        stage,
        journal: Some(journal),
    })
}

pub(super) fn verify_bound_stage(
    paths: StagePaths<'_>,
    nonce: Uuid,
    writable: bool,
) -> AppResult<BoundStage> {
    let owner = read_owner(paths, nonce)?;
    let stage = anchor_existing_sqlite(paths.stage, writable)?;
    if stage.identity() != &owner.stage_native_identity {
        return invalid("stage native file identity does not match its owner");
    }
    stage.verify_path(paths.stage)?;
    if !paths.journal.exists() {
        return Ok(BoundStage {
            stage,
            journal: None,
        });
    }
    let journal = anchor_existing_sqlite(paths.journal, true)?;
    if journal.identity() != &owner.journal_native_identity {
        return invalid("journal native file identity does not match its owner");
    }
    journal.verify_path(paths.journal)?;
    Ok(BoundStage {
        stage,
        journal: Some(journal),
    })
}

pub(super) fn remove_owned_partial(paths: StagePaths<'_>, nonce: Uuid) -> AppResult<()> {
    if !paths.owner.exists() {
        return if paths.any_exists() {
            invalid("an unowned SQLite stage is preserved")
        } else {
            Ok(())
        };
    }
    if !paths.journal.exists() {
        return invalid("an owned partial SQLite journal is absent");
    }
    let bound = verify_bound_stage(paths, nonce, true)?;
    let stage = bound.stage.identity().clone();
    bound.retire_journal(paths)?;
    delete_file_with_identity(paths.stage, &stage)?;
    remove_synced(paths.owner)
}

pub(super) fn retire_orphan_owner(paths: StagePaths<'_>, nonce: Uuid) -> AppResult<()> {
    if !paths.owner.exists() {
        return Ok(());
    }
    if paths.stage.exists() || paths.journal.exists() {
        return invalid("stage owner is not orphaned");
    }
    read_owner(paths, nonce)?;
    remove_synced(paths.owner)
}

fn read_owner(paths: StagePaths<'_>, nonce: Uuid) -> AppResult<StageOwner> {
    let owner: StageOwner = read(paths.owner)?;
    if owner.nonce != nonce
        || owner.stage_name != file_name(paths.stage)?
        || owner.journal_name != file_name(paths.journal)?
    {
        return invalid("stage owner does not match its build intent");
    }
    Ok(owner)
}
