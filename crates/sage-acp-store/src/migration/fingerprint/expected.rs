use std::sync::{Mutex, OnceLock, PoisonError};

use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::super::schema_upgrade::{LATEST_VERSION, replay};
use super::{V10_LEGACY_SESSION_EVENTS, schema_fingerprint};

/// Each fingerprint depends only on the SQL in this program, so it is worked out once.
static EXPECTED: [OnceLock<String>; LATEST_VERSION as usize + 1] =
    [const { OnceLock::new() }; LATEST_VERSION as usize + 1];

/// The database of the last fingerprint. A new profile asks for one version after the other.
static REPLAYED: Mutex<Option<(u32, Connection)>> = Mutex::new(None);

pub(super) fn expected_schema_fingerprint(version: u32) -> AppResult<&'static str> {
    let slot = &EXPECTED[version as usize];
    if let Some(fingerprint) = slot.get() {
        return Ok(fingerprint);
    }
    let mut replayed = REPLAYED.lock().unwrap_or_else(PoisonError::into_inner);
    let (reached, mut connection) = match replayed.take() {
        Some(earlier) if earlier.0 < version => earlier,
        _ => (0, Connection::open_in_memory().db()?),
    };
    replay(&mut connection, reached + 1..=version)?;
    let fingerprint = schema_fingerprint(&connection)?;
    if version < LATEST_VERSION {
        *replayed = Some((version, connection));
    }
    Ok(slot.get_or_init(|| fingerprint))
}

pub(super) fn expected_legacy_v10_session_events_fingerprint() -> AppResult<String> {
    let mut expected = Connection::open_in_memory().db()?;
    replay(&mut expected, 1..=10)?;
    expected.execute_batch(V10_LEGACY_SESSION_EVENTS).db()?;
    schema_fingerprint(&expected)
}
