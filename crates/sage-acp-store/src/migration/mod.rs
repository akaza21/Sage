pub(crate) mod agent_file_writes;
pub(crate) mod backup;
pub(crate) mod build_intent;
pub(crate) mod catalog_capabilities;
pub(crate) mod chat_project_move_guard;
pub(crate) mod child_thread_states;
pub(crate) mod config_choices;
pub(crate) mod delegation_and_limits;
pub(crate) mod delegation_delivery;
pub(crate) mod file_artifact;
pub(crate) mod fingerprint;
#[cfg(any(test, feature = "test-support"))]
pub(crate) mod fixture_observation;
pub(crate) mod fork_rebind_identity_guard;
pub(crate) mod identity;
pub(crate) mod imported_history;
pub(crate) mod item_updated_index;
pub(crate) mod legacy;
pub(crate) mod legacy_events;
pub(crate) mod legacy_project;
pub(crate) mod limits;
pub(crate) mod manifest;
pub(crate) mod notifications;
pub(crate) mod opened;
pub(crate) mod operation_terminal_index;
pub(crate) mod paths;
pub(crate) mod platform;
pub(crate) mod platform_anchor;
pub(crate) mod post_v18;
pub(crate) mod private_projects;
pub(crate) mod probe;
pub(crate) mod publish;
pub(crate) mod schema_upgrade;
pub(crate) mod session_capabilities;
pub(crate) mod session_facts_turn_index;
pub(crate) mod session_resume_link;
pub(crate) mod session_scope;
pub(crate) mod sign_in_evidence_indexes;
pub(crate) mod stage_owner;
pub(crate) mod step;
#[cfg(any(test, feature = "test-support"))]
pub(crate) mod test_failpoint;
#[cfg(any(test, feature = "test-support"))]
pub(crate) mod test_schema;
pub(crate) mod title_provenance;
pub(crate) mod title_source;
pub(crate) mod tool_result_fold;
pub(crate) mod turn_app_closed_reason;
pub(crate) mod turn_undo_intent_indexes;
pub(crate) mod turn_usage_limit_reset;
pub(crate) mod v18_backup;
pub(crate) mod workspace_changes;

#[cfg(any(test, feature = "test-support"))]
pub(crate) use fingerprint::CURRENT_SCHEMA_VERSION;

#[cfg(any(test, feature = "test-support"))]
pub fn legacy_binding_digest(binding_id: &str, harness_version: &Option<String>) -> String {
    identity::legacy_binding_digest(binding_id, harness_version)
}
#[cfg(any(test, feature = "test-support"))]
pub(crate) use fingerprint::historical_object_sql;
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
    schema_upgrade::{apply_through_v18, build_fresh_v18, upgrade_current_through_v9},
};

#[cfg(test)]
use crate::project_migration;
#[cfg(test)]
use rusqlite::OptionalExtension;

#[cfg(all(test, windows))]
use self::manifest::{ReplacementManifest, write_stage};
#[cfg(test)]
use self::schema_upgrade::{apply_v5, apply_v6};

const INITIAL: &str = include_str!("../../migrations/001_initial.sql");
const V2: &str = include_str!("../../migrations/002_diff_tabs.sql");
const V3: &str = include_str!("../../migrations/003_editor_buffers.sql");
const V6: &str = include_str!("../../migrations/006_resource_trash_intents.sql");
const V7: &str = include_str!("../../migrations/007_acp_activation_abort.sql");
const V8: &str = include_str!("../../migrations/008_permission_decisions.sql");
const V9: &str = include_str!("../../migrations/009_cancelled_permissions.sql");
const V10: &str = include_str!("../../migrations/010_acp_file_change_snapshots.sql");
const V11: &str = include_str!("../../migrations/011_turn_usage_snapshots.sql");
const V12: &str = include_str!("../../migrations/012_browser_tabs.sql");
const V13: &str = include_str!("../../migrations/013_chat_queued_prompts.sql");
const V14: &str = include_str!("../../migrations/014_chat_image_artifacts.sql");
const V15: &str = include_str!("../../migrations/015_acp_child_thread_bindings.sql");
const V16: &str = include_str!("../../migrations/016_acp_child_thread_transcripts.sql");

#[cfg(all(any(test, feature = "test-support"), not(windows)))]
pub fn complete_v4_upgrade_for_test(connection: &mut Connection) -> AppResult<()> {
    apply_through_v18(connection)
}

pub fn open_or_migrate(path: &Path) -> AppResult<OpenedDatabase> {
    let mut opened = open_through_v18(path)?;
    let paths = (path != Path::new(":memory:"))
        .then(|| MigrationPaths::new(path))
        .transpose()?;
    let _lock = paths
        .as_ref()
        .map(|paths| MigrationLock::acquire(paths.parent()))
        .transpose()?;
    post_v18::apply(&mut opened.connection)?;
    Ok(opened)
}

fn open_through_v18(path: &Path) -> AppResult<OpenedDatabase> {
    if path == Path::new(":memory:") {
        let mut connection = Connection::open_in_memory().db()?;
        build_fresh_v18(&mut connection)?;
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
            build_fresh_v18(&mut connection)?;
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
            let needs_full_integrity =
                had_wal || source_schema != fingerprint::CURRENT_SCHEMA_CLASS;
            verify_current_with_integrity(&connection, needs_full_integrity)?;
            anchor.verify_path(path)?;
            Ok(opened_database(connection, anchor))
        }
        class if class.has_reached(SchemaClass::CurrentV5) => {
            upgrade_current_through_v9(&paths, class)
        }
        class if class.is_legacy() => migrate_replacement(&paths),
        _ => Err(AppError::InvalidRequest(
            "database schema is not admitted for migration".into(),
        )),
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
    #[cfg(any(test, feature = "test-support"))]
    test_failpoint::hit("postcommit-reopen")?;
    let anchor = platform::anchor_existing_sqlite(&paths.live, true)?;
    let connection = Connection::open(&paths.live).db()?;
    verify_current(&connection)?;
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
    apply_through_v18(&mut destination)?;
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

#[cfg(all(test, windows))]
fn inject_replacement_build_failure_once() {
    test_failpoint::arm("replacement-build");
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
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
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

fn invalid<T>(message: &str) -> AppResult<T> {
    Err(AppError::InvalidRequest(message.into()))
}

#[cfg(test)]
pub(crate) mod tests;
