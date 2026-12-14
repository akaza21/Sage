//! Black-box contract tests for `sage-db` read pool bounding, timeout, and recovery.
//!
//! Contracts locked in:
//! 1. In-memory databases have no pooled reader; disk databases expose a bounded read-only pool
//!    that returns connections on drop and falls back cleanly after `checkpoint_and_close`.
//! 2. `Database::read_connection_timeout` fails cleanly with `AppError::ResourceLimit` instead
//!    of waiting indefinitely when the 2-reader pool is saturated, and succeeds once a reader drops.

use std::path::Path;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use sage_core::error::{AppError, AppResult};
use sage_db::database::{Database, DatabaseOptions, PathAnchor, READ_POOL_ACQUIRE_TIMEOUT};
use sage_db::physical_storage::StorageLimits;

#[derive(Debug)]
struct Unanchored;

impl PathAnchor for Unanchored {
    fn verify_path(&self, _path: &Path) -> AppResult<()> {
        Ok(())
    }
}

fn options() -> DatabaseOptions {
    DatabaseOptions {
        reader_busy_timeout: Duration::from_millis(250),
        storage_limits: StorageLimits::production(),
    }
}

struct Profile(sage_test_support::temp_dir::TestTempDir);

impl Profile {
    fn new(name: &str) -> Self {
        Self(sage_test_support::temp_dir::TestTempDir::new(&format!(
            "sage-db-{name}"
        )))
    }

    fn open(&self) -> Database {
        let path = self.0.join("sage.db");
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch("CREATE TABLE facts(value INTEGER); INSERT INTO facts VALUES (7);")
            .unwrap();
        Database::open(&path, connection, Unanchored, options()).unwrap()
    }
}

fn read_fact(connection: &Connection) -> i64 {
    connection
        .query_row("SELECT value FROM facts", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn in_memory_pooled_and_closed_read_pool_contracts() {
    let mem = Database::open(
        Path::new(":memory:"),
        Connection::open_in_memory().unwrap(),
        Unanchored,
        options(),
    )
    .unwrap();
    let writer = mem.connection();
    assert!(mem.try_pooled_read_connection().is_none());
    drop(writer);

    let profile = Profile::new("try-pooled");
    let database = profile.open();
    let writer = database.connection();
    let readers: Vec<_> = (0..2)
        .map(|_| {
            database
                .try_pooled_read_connection()
                .expect("idle pooled reader")
        })
        .collect();
    for reader in &readers {
        assert_eq!(read_fact(reader), 7);
        assert!(reader.execute("INSERT INTO facts VALUES (8)", []).is_err());
    }
    assert!(database.try_pooled_read_connection().is_none());
    drop(writer);
    drop(readers);

    let held = database
        .try_pooled_read_connection()
        .expect("returned reader");
    database.checkpoint_and_close().unwrap();
    assert!(database.try_pooled_read_connection().is_none());
    drop(held);
    assert_eq!(read_fact(&database.read_connection()), 7);
}

#[test]
fn read_pool_acquire_times_out_cleanly_when_saturated_and_recovers_on_drop() {
    assert_eq!(READ_POOL_ACQUIRE_TIMEOUT, Duration::from_secs(10));
    let profile = Profile::new("acquire-timeout");
    let database = profile.open();
    let r1 = database
        .read_connection_timeout(Duration::from_millis(50))
        .expect("first pooled reader");
    let r2 = database
        .read_connection_timeout(Duration::from_millis(50))
        .expect("second pooled reader");

    let start = Instant::now();
    let err = database
        .read_connection_timeout(Duration::from_millis(40))
        .err()
        .expect("saturated 2-reader pool must return busy error");
    assert!(
        matches!(err, AppError::ResourceLimit(_)),
        "expected ResourceLimit, got {err:?}"
    );
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "timeout waited too long: {:?}",
        start.elapsed()
    );

    drop(r1);
    let r3 = database
        .read_connection_timeout(Duration::from_millis(50))
        .expect("pool recovers immediately after reader drops");
    assert_eq!(read_fact(&r3), 7);
    drop(r2);
}
