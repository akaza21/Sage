use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::database::Database;
use sage_db::error::SqliteResultExt;

pub(super) fn with_snapshot<ResultValue>(
    database: &Database,
    limit: Duration,
    cancel: Option<&Arc<AtomicBool>>,
    search: impl FnOnce(&Connection, Instant) -> AppResult<ResultValue>,
) -> AppResult<ResultValue> {
    let mut reader = database.chat_search_reader();
    let mut locked;
    let connection: &mut Connection = if let Some(reader) = reader.as_mut() {
        reader
    } else {
        locked = database.connection();
        &mut locked
    };
    let started = Instant::now();
    let cancel_flag = cancel.cloned();
    connection
        .progress_handler(
            1_000,
            Some(move || {
                started.elapsed() >= limit
                    || cancel_flag
                        .as_ref()
                        .is_some_and(|flag| flag.load(Ordering::Acquire))
            }),
        )
        .db()?;
    let reset = ResetProgress(connection);
    let _snapshot = reset.0.unchecked_transaction().db()?;
    search(reset.0, started)
}

struct ResetProgress<'connection>(&'connection mut Connection);

impl Drop for ResetProgress<'_> {
    fn drop(&mut self) {
        let _ = self.0.progress_handler(0, None::<fn() -> bool>);
    }
}
