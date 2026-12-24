use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;

use sage_core::error::AppError;

use super::{
    MigrationPaths,
    fingerprint::{self, SchemaClass, database_fingerprint, file_fingerprint, open_read_only},
    open_or_migrate, test_failpoint,
    test_schema::create_v4,
};

#[cfg(test)]
pub(crate) struct TestDir(
    pub sage_test_support::temp_dir::TestTempDir,
    #[expect(
        dead_code,
        reason = "held so the override lasts as long as the directory"
    )]
    test_failpoint::AvailableBytesGuard,
);

#[cfg(test)]
impl TestDir {
    pub(crate) fn new() -> Self {
        let available_bytes = test_failpoint::override_available_bytes(u64::MAX);
        Self(
            sage_test_support::temp_dir::TestTempDir::new("sage-migration-test"),
            available_bytes,
        )
    }

    pub(crate) fn database(&self) -> PathBuf {
        self.0.join("sage.db")
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct FixtureSqliteState {
    main: fingerprint::FileFingerprint,
    wal: fingerprint::FileFingerprint,
    shm: fingerprint::FileFingerprint,
    database: fingerprint::DatabaseFingerprint,
}

pub(super) fn fixture_sqlite_state(paths: &MigrationPaths) -> FixtureSqliteState {
    let connection = open_read_only(&paths.live).unwrap();
    let database = database_fingerprint(&connection).unwrap();
    drop(connection);
    FixtureSqliteState {
        main: file_fingerprint(&paths.live).unwrap(),
        wal: file_fingerprint(&paths.live_wal).unwrap(),
        shm: file_fingerprint(&paths.live_shm).unwrap(),
        database,
    }
}

pub struct FixtureInsufficientSpaceObservation {
    pub accepted: bool,
    pub error: Option<&'static str>,
    pub sqlite_writes: u64,
    pub backup_created: bool,
}

pub fn fixture_insufficient_space_observation(
    root: &Path,
    available_bytes: u64,
) -> FixtureInsufficientSpaceObservation {
    let _base_available_bytes = test_failpoint::override_available_bytes(u64::MAX);
    let database = root.join("sage.db");
    create_v4(&database, true);
    let paths = MigrationPaths::new(&database).unwrap();
    let before = fixture_sqlite_state(&paths);
    assert_eq!(before.database.schema, SchemaClass::LegacyV4);

    let available_bytes_guard = test_failpoint::override_available_bytes(available_bytes);
    let result = open_or_migrate(&database);
    drop(available_bytes_guard);
    let (accepted, error) = match result {
        Ok(connection) => {
            drop(connection);
            (true, None)
        }
        Err(AppError::ResourceLimit(_)) => (false, Some("ResourceLimit")),
        Err(error) => panic!("expected typed ResourceLimit, received {error}"),
    };

    let after = fixture_sqlite_state(&paths);
    let sqlite_writes = if before == after { 0 } else { 1 };
    let backup_created = [
        &paths.backup_stage,
        &paths.backup_journal,
        &paths.backup_build_intent,
        &paths.backup_stage_owner,
        &paths.backup_final,
        &paths.manifest_stage,
        &paths.manifest_final,
    ]
    .iter()
    .any(|path| path.exists());

    FixtureInsufficientSpaceObservation {
        accepted,
        error,
        sqlite_writes,
        backup_created,
    }
}
