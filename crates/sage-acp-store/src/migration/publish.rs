use std::path::Path;

use sage_core::error::AppResult;

use super::{
    backup::verify_sqlite,
    fingerprint::{
        FileFingerprint, SchemaClass, database_fingerprint, file_fingerprint, open_read_only,
    },
    invalid,
    manifest::{ReplacementManifest, read},
    paths::MigrationPaths,
    platform::rename_synced,
};
use sage_core::files::remove_synced;

pub(super) fn recover_or_publish(paths: &MigrationPaths) -> AppResult<bool> {
    if !paths.replacement_manifest.exists() {
        return Ok(false);
    }
    let manifest: ReplacementManifest = read(&paths.replacement_manifest)?;
    let source = &manifest.source_after_checkpoint;
    match super::probe::classify_live(paths)? {
        SchemaClass::Version(5..) => {
            verify_replacement(&paths.live, &manifest)?;
            if paths.replacement_stage.exists() {
                return invalid("the published database coexists with a replacement stage");
            }
        }
        SchemaClass::Version(_) => {
            if !paths.replacement_stage.exists() && !paths.retired_live.exists() {
                finish_restored_source(paths, &manifest)?;
                return Ok(false);
            }
            verify_moving(&paths.live, &paths.retired_live, &source.main, false)?;
            verify_source_rows(paths, &manifest)?;
            verify_moving(&paths.live_wal, &paths.retired_wal, &source.wal, true)?;
            let wal_retired = !paths.live_wal.exists();
            verify_moving(
                &paths.live_shm,
                &paths.retired_shm,
                &source.shm,
                wal_retired,
            )?;
            verify_replacement(&paths.replacement_stage, &manifest)?;
            move_verified(&paths.live_wal, &paths.retired_wal, &source.wal)?;
            move_verified(&paths.live_shm, &paths.retired_shm, &source.shm)?;
            move_verified(&paths.live, &paths.retired_live, &source.main)?;
            publish_stage(paths, &manifest)?;
        }
        SchemaClass::Fresh if !paths.live.exists() => {
            if !paths.replacement_stage.exists() {
                restore_retired_source(paths, &manifest)?;
                return Ok(false);
            }
            publish_stage(paths, &manifest)?;
        }
        _ => return invalid("unlisted replacement recovery state"),
    }
    remove_retired(paths, &manifest)?;
    Ok(true)
}

fn publish_stage(paths: &MigrationPaths, manifest: &ReplacementManifest) -> AppResult<()> {
    let source = &manifest.source_after_checkpoint;
    verify_file(&paths.retired_live, &source.main)?;
    verify_file(&paths.retired_wal, &source.wal)?;
    verify_file(&paths.retired_shm, &source.shm)?;
    if paths.live_wal.exists() || paths.live_shm.exists() {
        return invalid("old SQLite sidecars remain at the live name");
    }
    verify_replacement(&paths.replacement_stage, manifest)?;
    rename_synced(&paths.replacement_stage, &paths.live)?;
    verify_replacement(&paths.live, manifest)
}

fn remove_retired(paths: &MigrationPaths, manifest: &ReplacementManifest) -> AppResult<()> {
    let source = &manifest.source_after_checkpoint;
    let retired = [
        (&paths.retired_shm, &source.shm),
        (&paths.retired_wal, &source.wal),
        (&paths.retired_live, &source.main),
    ];
    for (path, expected) in retired {
        if path.exists() {
            verify_file(path, expected)?;
        }
    }
    for (path, _) in retired {
        remove_synced(path)?;
    }
    remove_synced(&paths.replacement_manifest)
}

fn restore_retired_source(paths: &MigrationPaths, manifest: &ReplacementManifest) -> AppResult<()> {
    let source = &manifest.source_after_checkpoint;
    verify_file(&paths.retired_live, &source.main)?;
    verify_moving(&paths.retired_shm, &paths.live_shm, &source.shm, true)?;
    let shm_restored = !paths.retired_shm.exists();
    verify_moving(
        &paths.retired_wal,
        &paths.live_wal,
        &source.wal,
        shm_restored,
    )?;
    move_verified(&paths.retired_shm, &paths.live_shm, &source.shm)?;
    move_verified(&paths.retired_wal, &paths.live_wal, &source.wal)?;
    move_verified(&paths.retired_live, &paths.live, &source.main)?;
    finish_restored_source(paths, manifest)
}

fn finish_restored_source(paths: &MigrationPaths, manifest: &ReplacementManifest) -> AppResult<()> {
    let source = &manifest.source_after_checkpoint;
    verify_file(&paths.live, &source.main)?;
    verify_source_rows(paths, manifest)?;
    verify_file(&paths.live_shm, &source.shm)?;
    verify_file(&paths.live_wal, &source.wal)?;
    if paths.has_retired() {
        return invalid("restored source coexists with retired artifacts");
    }
    remove_synced(&paths.replacement_manifest)
}

/// Checks a file that an interrupted run may already have moved, but only in its turn.
fn verify_moving(
    from: &Path,
    to: &Path,
    expected: &FileFingerprint,
    may_have_moved: bool,
) -> AppResult<()> {
    match (from.exists(), to.exists()) {
        (true, true) => invalid("a migration file exists under both of its names"),
        (false, true) if !may_have_moved => invalid("a migration file moved before its turn"),
        (false, true) => verify_file(to, expected),
        _ => verify_file(from, expected),
    }
}

fn move_verified(from: &Path, to: &Path, expected: &FileFingerprint) -> AppResult<()> {
    verify_moving(from, to, expected, true)?;
    if from.exists() {
        rename_synced(from, to)?;
    }
    Ok(())
}

fn verify_replacement(path: &Path, manifest: &ReplacementManifest) -> AppResult<()> {
    let expected = &manifest.replacement_database;
    if !matches!(expected.schema, SchemaClass::Version(5..)) {
        return invalid("replacement manifest does not name a current schema");
    }
    verify_file(path, &manifest.replacement)?;
    let connection = open_read_only(path)?;
    verify_sqlite(&connection)?;
    if database_fingerprint(&connection)? != *expected {
        return invalid("replacement database fingerprint mismatch");
    }
    Ok(())
}

fn verify_source_rows(paths: &MigrationPaths, manifest: &ReplacementManifest) -> AppResult<()> {
    let connection = open_read_only(&paths.live)?;
    verify_sqlite(&connection)?;
    if database_fingerprint(&connection)? != manifest.source_after_checkpoint.database {
        return invalid("legacy live logical fingerprint changed during migration");
    }
    Ok(())
}

/// A fingerprint also says that a file must not exist.
fn verify_file(path: &Path, expected: &FileFingerprint) -> AppResult<()> {
    if file_fingerprint(path)? != *expected {
        return invalid("migration artifact bytes do not match the manifest");
    }
    Ok(())
}
