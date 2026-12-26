use std::{fs, path::Path, time::Duration};

use rusqlite::{Connection, OpenFlags, backup::Backup};
use sage_db::error::SqliteResultExt;
use uuid::Uuid;

use sage_core::{
    error::{AppError, AppResult},
    time::now_millis,
};

use super::{
    fingerprint::{
        DatabaseFingerprint, FileFingerprint, SchemaClass, classify_connection,
        database_fingerprint, file_fingerprint, open_read_only,
    },
    invalid,
    limits::{MIGRATION_FREE_BYTES, TEMP_SQLITE_BYTES, preflight_original_schema},
    manifest::{
        AppIdentity, BackupBuildIntent, BackupManifest, BackupSource, ManifestVersion, read,
        write_stage,
    },
    paths::{MigrationPaths, file_name},
    platform::{anchor_existing_sqlite, rename_synced, require_free_bytes, sync_file},
    schema_upgrade::verify_foreign_keys,
    stage_owner,
};
use sage_core::files::remove_synced;

/// A backup that holds exactly the rows of its source.
pub(super) struct VerifiedBackup {
    pub(super) source: BackupSource,
    pub(super) backup_file: FileFingerprint,
}

pub(super) fn ensure(paths: &MigrationPaths) -> AppResult<VerifiedBackup> {
    with_pinned_source(paths, |source| {
        recover_backup_publication(paths, source)?;
        if !paths.backup_final.exists() || !paths.manifest_final.exists() {
            let intent = begin_backup_build(paths, source)?;
            create_backup_stage(paths, intent.nonce)?;
            verify_copy(&paths.backup_stage, &source.database)?;
            let manifest = BackupManifest {
                schema_version: ManifestVersion,
                app_identity: AppIdentity::Sage,
                source: source.clone(),
                backup: file_fingerprint(&paths.backup_stage)?,
                backup_database: source.database.clone(),
                created_at: now_millis(),
            };
            write_stage(&paths.manifest_stage, &manifest)?;
            publish_stages(paths, source, intent.nonce)?;
        }
        let verified = load_retained_pair(paths)?;
        if verified.source.database != source.database {
            return invalid("retained backup is bound to a different source database");
        }
        cleanup_backup_build(paths)?;
        Ok(verified)
    })
}

pub(super) fn recover_existing(
    paths: &MigrationPaths,
    expected_schema: SchemaClass,
) -> AppResult<Option<VerifiedBackup>> {
    with_pinned_source(paths, |source| {
        if source.database.schema != expected_schema {
            return invalid("backup recovery source schema changed before its pinned open");
        }
        recover_backup_publication(paths, source)?;
        let retained = (paths.backup_final.exists() && paths.manifest_final.exists())
            .then(|| load_retained_pair(paths))
            .transpose()?;
        if paths.backup_build_intent.exists() {
            let intent = read_backup_intent(paths, source)?;
            stage_owner::retire_orphan_owner(paths.backup_build(), intent.nonce)?;
            cleanup_backup_build(paths)?;
        } else if paths.backup_stage_owner.exists() || paths.backup_journal.exists() {
            return invalid("unowned backup recovery artifacts are preserved");
        }
        Ok(retained.filter(|backup| backup.source.database == source.database))
    })
}

fn with_pinned_source<T>(
    paths: &MigrationPaths,
    operation: impl FnOnce(&BackupSource) -> AppResult<T>,
) -> AppResult<T> {
    require_free_bytes(paths.parent(), MIGRATION_FREE_BYTES)?;
    let live_anchor = anchor_existing_sqlite(&paths.live, true)?;
    let source = Connection::open_with_flags(
        &paths.live,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .db()?;
    source
        .execute_batch("PRAGMA busy_timeout=0; BEGIN IMMEDIATE;")
        .db()?;
    let class = classify_connection(&source)?;
    preflight_original_schema(&source, &paths.live, class)?;
    verify_sqlite(&source)?;
    let source_set = source_set(paths, &source)?;
    let result = operation(&source_set)?;
    source.execute_batch("ROLLBACK").db()?;
    live_anchor.verify_path(&paths.live)?;
    source.close().map_err(|(_, error)| error).db()?;
    Ok(result)
}

pub(super) fn load_retained_pair(paths: &MigrationPaths) -> AppResult<VerifiedBackup> {
    read_pair(&paths.manifest_final, &paths.backup_final)
}

fn read_pair(manifest: &Path, backup: &Path) -> AppResult<VerifiedBackup> {
    let manifest: BackupManifest = read(manifest)?;
    let source = &manifest.source.database;
    if !source.schema.requires_retained_backup() || manifest.backup_database != *source {
        return invalid("backup manifest has an invalid source binding");
    }
    if file_fingerprint(backup)? != manifest.backup {
        return invalid("backup bytes do not match the manifest");
    }
    verify_copy(backup, source)?;
    Ok(VerifiedBackup {
        source: manifest.source,
        backup_file: manifest.backup,
    })
}

fn verify_copy(backup: &Path, source: &DatabaseFingerprint) -> AppResult<()> {
    let connection = open_read_only(backup)?;
    verify_sqlite(&connection)?;
    if database_fingerprint(&connection)? != *source {
        return invalid("backup is not a logical copy of its source");
    }
    Ok(())
}

fn recover_backup_publication(paths: &MigrationPaths, source: &BackupSource) -> AppResult<()> {
    let state = (
        paths.backup_stage.exists(),
        paths.manifest_stage.exists(),
        paths.backup_final.exists(),
        paths.manifest_final.exists(),
    );
    if matches!(
        state,
        (false, false, false, false) | (false, false, true, true)
    ) {
        return Ok(());
    }
    let nonce = read_backup_intent(paths, source)?.nonce;
    match state {
        (true, false, false, false) => {
            stage_owner::remove_owned_partial(paths.backup_build(), nonce)
        }
        (true, true, false, false) => publish_stages(paths, source, nonce),
        (false, true, true, false) => {
            stage_owner::retire_orphan_owner(paths.backup_build(), nonce)?;
            verify_pair_of(source, &paths.manifest_stage, &paths.backup_final)?;
            rename_synced(&paths.manifest_stage, &paths.manifest_final)
        }
        _ => invalid("unlisted or corrupt backup publication state"),
    }
}

fn create_backup_stage(paths: &MigrationPaths, nonce: Uuid) -> AppResult<()> {
    let source_anchor = anchor_existing_sqlite(&paths.live, false)?;
    let source = Connection::open_with_flags(
        &paths.live,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .db()?;
    let bound = stage_owner::create_bound_stage(paths.backup_build(), nonce)?;
    let copy = copy_database(&source, &paths.backup_stage)?;
    source.close().map_err(|(_, error)| error).db()?;
    source_anchor.verify_path(&paths.live)?;
    seal_stage(copy, bound, &paths.backup_stage)
}

pub(super) fn copy_database(source: &Connection, stage: &Path) -> AppResult<Connection> {
    let mut copy = Connection::open(stage).db()?;
    copy.pragma_update(None, "journal_mode", "TRUNCATE").db()?;
    let page_size: i64 = source
        .pragma_query_value(None, "page_size", |row| row.get(0))
        .db()?;
    copy.pragma_update(None, "page_size", page_size).db()?;
    let pages = TEMP_SQLITE_BYTES as i64 / page_size.max(1);
    copy.pragma_update(None, "max_page_count", pages).db()?;
    Backup::new(source, &mut copy)
        .db()?
        .run_to_completion(256, Duration::ZERO, None)
        .db()?;
    Ok(copy)
}

pub(super) fn seal_stage(
    copy: Connection,
    bound: stage_owner::BoundStage,
    stage: &Path,
) -> AppResult<()> {
    copy.close().map_err(|(_, error)| error).db()?;
    bound.stage.verify_path(stage)?;
    bound.stage.sync()?;
    drop(bound);
    if fs::metadata(stage)?.len() > TEMP_SQLITE_BYTES {
        return Err(AppError::ResourceLimit(
            "migration stage exceeds the 1 GiB limit".into(),
        ));
    }
    sync_file(stage)
}

pub(super) fn begin_backup_build(
    paths: &MigrationPaths,
    source: &BackupSource,
) -> AppResult<BackupBuildIntent> {
    if paths.backup_build_intent.exists() {
        let intent = read_backup_intent(paths, source)?;
        stage_owner::retire_orphan_owner(paths.backup_build(), intent.nonce)?;
        return Ok(intent);
    }
    if paths.backup_build().any_exists() {
        return invalid("unowned backup build artifacts are preserved");
    }
    let intent = BackupBuildIntent {
        schema_version: ManifestVersion,
        app_identity: AppIdentity::Sage,
        source_database: source.database.clone(),
        backup_stage_name: file_name(&paths.backup_stage)?.into(),
        backup_journal_name: file_name(&paths.backup_journal)?.into(),
        nonce: Uuid::new_v4(),
    };
    write_stage(&paths.backup_build_intent, &intent)?;
    Ok(intent)
}

fn read_backup_intent(
    paths: &MigrationPaths,
    source: &BackupSource,
) -> AppResult<BackupBuildIntent> {
    let intent: BackupBuildIntent = read(&paths.backup_build_intent)?;
    if intent.source_database != source.database
        || intent.backup_stage_name != file_name(&paths.backup_stage)?
        || intent.backup_journal_name != file_name(&paths.backup_journal)?
    {
        return invalid("backup build intent does not match the pinned source");
    }
    Ok(intent)
}

fn cleanup_backup_build(paths: &MigrationPaths) -> AppResult<()> {
    if paths.backup_journal.exists() || paths.backup_stage.exists() {
        return invalid("backup build artifacts remain after publication");
    }
    remove_synced(&paths.backup_stage_owner)?;
    remove_synced(&paths.backup_build_intent)
}

fn publish_stages(paths: &MigrationPaths, source: &BackupSource, nonce: Uuid) -> AppResult<()> {
    let build = paths.backup_build();
    let bound = stage_owner::verify_bound_stage(build, nonce, false)?;
    verify_pair_of(source, &paths.manifest_stage, &paths.backup_stage)?;
    bound.retire_journal(build)?;
    rename_synced(&paths.backup_stage, &paths.backup_final)?;
    rename_synced(&paths.manifest_stage, &paths.manifest_final)
}

fn verify_pair_of(source: &BackupSource, manifest: &Path, backup: &Path) -> AppResult<()> {
    if read_pair(manifest, backup)?.source != *source {
        return invalid("backup publication source identity changed");
    }
    Ok(())
}

pub(super) fn source_set(
    paths: &MigrationPaths,
    connection: &Connection,
) -> AppResult<BackupSource> {
    Ok(BackupSource {
        database: database_fingerprint(connection)?,
        main: file_fingerprint(&paths.live)?,
        wal: file_fingerprint(&paths.live_wal)?,
    })
}

pub(super) fn verify_sqlite(connection: &Connection) -> AppResult<()> {
    let quick: String = connection
        .query_row("PRAGMA quick_check(1)", [], |row| row.get(0))
        .db()?;
    if quick != "ok" {
        return invalid("SQLite quick_check failed");
    }
    verify_foreign_keys(connection)
}
