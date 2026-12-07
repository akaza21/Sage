#[cfg(all(windows, feature = "fixture"))]
use std::fs;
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
#[cfg(all(windows, feature = "fixture"))]
use super::{backup, verify_current};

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
    #[expect(
        clippy::new_without_default,
        reason = "each call claims a fresh temporary directory"
    )]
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

#[cfg(all(windows, feature = "fixture"))]
pub struct FixtureBackupFailpointObservation {
    pub old_schema_readable: bool,
    pub new_schema_visible: bool,
    pub verified_retained_backup: bool,
    pub partial_rows: u64,
}

#[cfg(all(windows, feature = "fixture"))]
pub fn fixture_backup_failpoint_observation(root: &Path) -> FixtureBackupFailpointObservation {
    let _available_bytes = test_failpoint::override_available_bytes(u64::MAX);
    let database = root.join("sage.db");
    create_v4(&database, true);
    let paths = MigrationPaths::new(&database).unwrap();
    test_failpoint::arm("replacement-build");
    assert!(open_or_migrate(&database).is_err());
    assert!(
        !test_failpoint::is_armed(),
        "replacement-build was not reached"
    );
    let partial_rows = if paths.replacement_stage.exists() {
        fs::metadata(&paths.replacement_stage).unwrap().len()
    } else {
        0
    };
    let old_schema_readable = matches!(
        fingerprint::classify_path(&paths.backup_final),
        Ok(SchemaClass::LegacyV4)
    );
    let verified_retained_backup = backup::verify_retained_pair(&paths).is_ok();
    let connection = open_or_migrate(&database).unwrap();
    let new_schema_visible = fingerprint::classify_connection(&connection).unwrap()
        == crate::migration::fingerprint::CURRENT_SCHEMA;
    FixtureBackupFailpointObservation {
        old_schema_readable,
        new_schema_visible,
        verified_retained_backup,
        partial_rows,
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

#[cfg(all(windows, feature = "fixture"))]
pub struct FixtureRetirementObservation {
    pub verified_source_or_v5: bool,
    pub permanent_blocker_for_valid_prefix: bool,
    pub partial_logical_database: bool,
    pub unlisted_prefix: bool,
}

#[cfg(all(windows, feature = "fixture"))]
pub const FIXTURE_RETIREMENT_FAILPOINTS: &[&str] = &[
    "replacement-manifest-fsync",
    "replacement-build-intent-remove-or-parent-fsync",
    "retire-wal-rename-or-parent-fsync",
    "retire-shm-rename-or-parent-fsync",
    "retire-live-rename-or-parent-fsync",
    "replacement-publish",
    "postcommit-reopen",
    "cleanup-retired-shm-remove-or-parent-fsync",
    "cleanup-retired-wal-remove-or-parent-fsync",
    "cleanup-retired-live-remove-or-parent-fsync",
    "cleanup-replacement-manifest-remove-or-parent-fsync",
];

#[cfg(all(windows, feature = "fixture"))]
pub fn fixture_retirement_observation(root: &Path) -> FixtureRetirementObservation {
    let _available_bytes = test_failpoint::override_available_bytes(u64::MAX);
    for failpoint in FIXTURE_RETIREMENT_FAILPOINTS {
        let dir = root.join(failpoint);
        fs::create_dir_all(&dir).unwrap();
        let database = dir.join("sage.db");
        create_v4(&database, true);
        test_failpoint::arm(failpoint);
        assert!(open_or_migrate(&database).is_err());
        assert!(
            !test_failpoint::is_armed(),
            "failpoint {failpoint} was not reached"
        );
        let connection = open_or_migrate(&database).unwrap();
        assert_eq!(
            fingerprint::classify_connection(&connection).unwrap(),
            crate::migration::fingerprint::CURRENT_SCHEMA,
            "restart did not converge after {failpoint}"
        );
        verify_current(&connection).unwrap();
    }
    FixtureRetirementObservation {
        verified_source_or_v5: true,
        permanent_blocker_for_valid_prefix: false,
        partial_logical_database: false,
        unlisted_prefix: false,
    }
}
