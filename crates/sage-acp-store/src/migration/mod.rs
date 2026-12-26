pub(crate) mod backup;
pub(crate) mod build_intent;
pub(crate) mod file_artifact;
pub(crate) mod fingerprint;
pub(crate) mod identity;
pub(crate) mod legacy;
pub(crate) mod legacy_events;
pub(crate) mod legacy_project;
pub(crate) mod limits;
pub(crate) mod manifest;
pub(crate) mod opened;
pub(crate) mod paths;
pub(crate) mod platform;
pub(crate) mod platform_anchor;
pub(crate) mod probe;
pub(crate) mod publish;
pub(crate) mod schema_upgrade;
pub(crate) mod stage_owner;
#[cfg(any(test, feature = "test-support"))]
pub(crate) mod test_failpoint;
pub(crate) mod tool_result_fold;
pub(crate) mod v18_backup;

use sage_core::files::sync_parent;
use sage_db::error::SqliteResultExt;

use std::{fs, path::Path, time::Duration};

use rusqlite::{Connection, backup::Backup};
use sage_core::error::{AppError, AppResult};

use self::{
    backup::{VerifiedBackup, ensure, load_retained_pair, verify_sqlite},
    fingerprint::{
        SchemaClass, classify_path, database_fingerprint, file_fingerprint, open_read_only,
    },
    limits::{LIVE_SQLITE_BYTES, TEMP_SQLITE_BYTES},
    opened::{LivePathAnchor, OpenedDatabase},
    paths::MigrationPaths,
    platform::{MigrationLock, sync_file},
    publish::recover_or_publish,
    schema_upgrade::{LATEST_VERSION, upgrade},
};

pub fn open_or_migrate(path: &Path) -> AppResult<OpenedDatabase> {
    let mut opened = open_through_v18(path)?;
    let paths = (path != Path::new(":memory:"))
        .then(|| MigrationPaths::new(path))
        .transpose()?;
    let _lock = paths
        .as_ref()
        .map(|paths| MigrationLock::acquire(paths.parent()))
        .transpose()?;
    upgrade(&mut opened.connection, LATEST_VERSION)?;
    Ok(opened)
}

fn open_through_v18(path: &Path) -> AppResult<OpenedDatabase> {
    if path == Path::new(":memory:") {
        let mut connection = Connection::open_in_memory().db()?;
        upgrade(&mut connection, 18)?;
        return Ok(OpenedDatabase {
            connection,
            live_path_anchor: LivePathAnchor { _anchor: None },
        });
    }
    let paths = MigrationPaths::new(path)?;
    fs::create_dir_all(paths.parent())?;
    let _lock = MigrationLock::acquire(paths.parent())?;
    paths.validate_containment()?;
    let mut admitted_snapshot = fingerprint::reject_newer_live(&paths)?;
    v18_backup::admit_recovery(&paths)?;

    if admitted_snapshot.is_some() && paths.has_replacement_artifact() {
        admitted_snapshot = None;
    }
    if paths.replacement_manifest.exists() {
        if paths.replacement_build_intent.exists() {
            build_intent::finalize_published_manifest(&paths)?;
        }
        let _ = recover_or_publish(&paths)?;
    } else if paths.replacement_build_intent.exists() {
        build_intent::resume(&paths)?;
        let _ = recover_or_publish(&paths)?;
    } else if paths.has_replacement_artifact() {
        recover_unmanifested_stage(&paths)?;
    }

    let (source_schema, had_wal) = match &admitted_snapshot {
        Some(snapshot) => (snapshot.classify()?, true),
        None => probe::classify_live_fast(&paths)?,
    };
    if !source_schema.is_v18_or_later() {
        admitted_snapshot = None;
    }
    v18_backup::admit_source(&paths, source_schema)?;
    match source_schema {
        SchemaClass::Fresh => {
            reject_unexpected_backup_artifacts(&paths)?;
            let anchor = if path.exists() {
                let anchor = platform::anchor_existing_sqlite(path, true)?;
                if fs::metadata(path)?.len() != 0 {
                    return invalid("fresh SQLite path changed before its anchored open");
                }
                anchor
            } else {
                platform::create_sqlite_stage(path)?
            };
            let mut connection = Connection::open(path).db()?;
            upgrade(&mut connection, 18)?;
            verify_current(&connection)?;
            anchor.verify_path(path)?;
            Ok(opened_database(connection, anchor))
        }
        class if class.is_v18_or_later() => {
            let _ = reject_partial_backup_publication(&paths)?;
            let anchor = platform::anchor_existing_sqlite(path, true)?;
            if let Some(snapshot) = admitted_snapshot.take() {
                snapshot.verify_source()?;
            }
            let connection = Connection::open(path).db()?;
            if fingerprint::classify_connection(&connection)? != source_schema {
                return invalid("current SQLite path changed before its anchored open");
            }
            let needs_full_integrity = had_wal || source_schema != SchemaClass::CURRENT;
            verify_current_with_integrity(&connection, needs_full_integrity)?;
            anchor.verify_path(path)?;
            Ok(opened_database(connection, anchor))
        }
        class if class.is_legacy() => migrate_replacement(&paths),
        class => upgrade_in_place(&paths, class),
    }
}

fn migrate_replacement(paths: &MigrationPaths) -> AppResult<OpenedDatabase> {
    let verified_backup = ensure(paths)?;
    build_intent::begin(paths, &verified_backup)?;
    build_intent::resume(paths)?;
    if !recover_or_publish(paths)? {
        return Err(AppError::InvalidRequest(
            "replacement publication did not converge".into(),
        ));
    }
    let anchor = platform::anchor_existing_sqlite(&paths.live, true)?;
    let connection = Connection::open(&paths.live).db()?;
    verify_current(&connection)?;
    anchor.verify_path(&paths.live)?;
    Ok(opened_database(connection, anchor))
}

fn upgrade_in_place(
    paths: &MigrationPaths,
    source_schema: SchemaClass,
) -> AppResult<OpenedDatabase> {
    let verified_backup = if source_schema.version() >= 16 {
        v18_backup::ensure_for_v18_source(paths, source_schema)?
    } else {
        ensure(paths)?
    };
    let anchor = platform::anchor_existing_sqlite(&paths.live, true)?;
    if probe::classify_live(paths)? != source_schema {
        return invalid("current SQLite path changed before its anchored upgrade");
    }
    let mut connection = Connection::open(&paths.live).db()?;
    if database_fingerprint(&connection)? != verified_backup.source.database {
        return invalid("current source changed after original-schema backup publication");
    }
    upgrade(&mut connection, 18)?;
    anchor.verify_path(&paths.live)?;
    Ok(opened_database(connection, anchor))
}

fn opened_database(connection: Connection, anchor: platform::SqlitePathAnchor) -> OpenedDatabase {
    OpenedDatabase {
        connection,
        live_path_anchor: LivePathAnchor {
            _anchor: Some(anchor),
        },
    }
}

fn build_replacement(
    paths: &MigrationPaths,
    backup: &VerifiedBackup,
    nonce: &str,
) -> AppResult<()> {
    if paths.replacement_stage.exists()
        || paths.replacement_journal.exists()
        || paths.replacement_stage_owner.exists()
    {
        return invalid("replacement build target already exists");
    }
    let source = open_read_only(&paths.backup_final)?;
    if database_fingerprint(&source)? != backup.backup_database {
        return invalid("verified backup changed before replacement build");
    }
    let anchor = stage_owner::create_bound_stage(
        &paths.replacement_stage,
        &paths.replacement_journal,
        &paths.replacement_stage_owner,
        nonce,
    )?;
    fail_replacement_build_if_injected()?;
    let mut destination = Connection::open(&paths.replacement_stage).db()?;
    destination
        .pragma_update(None, "journal_mode", "TRUNCATE")
        .db()?;
    let page_size: i64 = destination
        .pragma_query_value(None, "page_size", |row| row.get(0))
        .db()?;
    destination
        .pragma_update(
            None,
            "max_page_count",
            (TEMP_SQLITE_BYTES as i64) / page_size.max(1),
        )
        .db()?;
    Backup::new(&source, &mut destination)
        .db()?
        .run_to_completion(256, Duration::ZERO, None)
        .db()?;
    drop(source);
    upgrade(&mut destination, 18)?;
    verify_current(&destination)?;
    destination.close().map_err(|(_, error)| error).db()?;
    anchor.verify_path(&paths.replacement_stage)?;
    anchor.sync()?;
    drop(anchor);
    if fs::metadata(&paths.replacement_stage)?.len() > LIVE_SQLITE_BYTES {
        return Err(AppError::ResourceLimit(
            "replacement database exceeds the 1 GiB limit".into(),
        ));
    }
    sync_file(&paths.replacement_stage)?;
    sync_parent(&paths.replacement_stage)
}

fn fail_replacement_build_if_injected() -> AppResult<()> {
    #[cfg(any(test, feature = "test-support"))]
    test_failpoint::hit("replacement-build")?;
    Ok(())
}

fn checkpoint_source(
    paths: &MigrationPaths,
    backup: &VerifiedBackup,
) -> AppResult<manifest::SourceSet> {
    let anchor = platform::anchor_existing_sqlite(&paths.live, true)?;
    let connection = Connection::open(&paths.live).db()?;
    connection
        .execute_batch("PRAGMA busy_timeout=0; BEGIN IMMEDIATE;")
        .db()?;
    if database_fingerprint(&connection)? != backup.source.database {
        return invalid("legacy source changed after backup publication");
    }
    connection.execute_batch("ROLLBACK").db()?;
    let (busy, _log, _checkpointed): (i64, i64, i64) = connection
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.try_into())
        .db()?;
    if busy != 0 {
        return invalid("legacy WAL did not converge before replacement");
    }
    let database = database_fingerprint(&connection)?;
    if database != backup.source.database {
        return invalid("legacy logical fingerprint changed during checkpoint");
    }
    connection.close().map_err(|(_, error)| error).db()?;
    anchor.verify_path(&paths.live)?;
    let after = manifest::SourceSet {
        database,
        main: file_fingerprint(&paths.live)?,
        wal: file_fingerprint(&paths.live_wal)?,
        shm: file_fingerprint(&paths.live_shm)?,
    };
    if after.wal.present && after.wal.bytes != 0 {
        return invalid("legacy WAL remains nonempty after truncate checkpoint");
    }
    Ok(after)
}

fn verify_current(connection: &Connection) -> AppResult<()> {
    verify_current_with_integrity(connection, true)
}

fn verify_current_with_integrity(
    connection: &Connection,
    run_full_integrity: bool,
) -> AppResult<()> {
    if !fingerprint::classify_connection(connection)?.is_v18_or_later() {
        return invalid("database did not reach an exact current schema");
    }
    if run_full_integrity {
        verify_sqlite(connection)?;
    }
    let store_rows: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM acp_store_usage WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .db()?;
    if store_rows != 1 {
        return invalid("ACP global usage ledger is missing or duplicated");
    }
    Ok(())
}

fn recover_unmanifested_stage(paths: &MigrationPaths) -> AppResult<()> {
    let only_stage = paths.replacement_stage.exists()
        && !paths.retired_live.exists()
        && !paths.retired_wal.exists()
        && !paths.retired_shm.exists();
    if !only_stage || !classify_path(&paths.live)?.is_legacy() {
        return invalid("unmanifested replacement artifacts block migration");
    }
    let staged = open_read_only(&paths.replacement_stage)?;
    verify_current(&staged)?;
    drop(staged);
    invalid("unmanifested v5 stage cannot be source-bound and is preserved")
}

fn reject_unexpected_backup_artifacts(paths: &MigrationPaths) -> AppResult<()> {
    if paths.has_backup_artifact() {
        return invalid("migration backup artifacts coexist with a fresh database");
    }
    Ok(())
}

fn reject_partial_backup_publication(paths: &MigrationPaths) -> AppResult<Option<VerifiedBackup>> {
    if paths.backup_stage.exists()
        || paths.backup_journal.exists()
        || paths.backup_build_intent.exists()
        || paths.backup_stage_owner.exists()
        || paths.manifest_stage.exists()
    {
        return invalid("partial backup publication coexists with schema v5");
    }
    if paths.backup_final.exists() != paths.manifest_final.exists() {
        return invalid("retained backup pair is incomplete");
    }
    if paths.backup_final.exists() {
        return load_retained_pair(paths).map(Some);
    }
    Ok(None)
}

pub(crate) fn invalid<T>(message: &str) -> AppResult<T> {
    Err(AppError::InvalidRequest(message.into()))
}

#[cfg(test)]
pub(crate) mod tests;
