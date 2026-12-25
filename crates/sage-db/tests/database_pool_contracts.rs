use std::path::Path;
use std::time::Duration;

use rusqlite::Connection;
use sage_core::error::{AppError, AppResult};
use sage_db::database::{Database, DatabaseOptions, PathAnchor};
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
fn the_read_pool_serves_two_readers_of_an_open_file_database() {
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
        .map(|_| database.try_pooled_read_connection().unwrap())
        .collect();
    for reader in &readers {
        assert_eq!(read_fact(reader), 7);
        assert!(reader.execute("INSERT INTO facts VALUES (8)", []).is_err());
    }
    assert!(database.try_pooled_read_connection().is_none());
    drop(writer);
    drop(readers);

    let held = database.try_pooled_read_connection().unwrap();
    database.checkpoint_and_close().unwrap();
    assert!(database.try_pooled_read_connection().is_none());
    drop(held);
    assert_eq!(read_fact(&database.read_connection()), 7);
}

#[test]
fn a_full_read_pool_refuses_in_time_and_recovers_when_a_reader_is_returned() {
    let profile = Profile::new("acquire-timeout");
    let database = profile.open();
    let timeout = Duration::from_millis(50);
    let first = database.read_connection_timeout(timeout).unwrap();
    let _second = database.read_connection_timeout(timeout).unwrap();
    assert!(matches!(
        database.read_connection_timeout(timeout),
        Err(AppError::ResourceLimit(_))
    ));
    drop(first);
    let returned = database.read_connection_timeout(timeout).unwrap();
    assert_eq!(read_fact(&returned), 7);
}
