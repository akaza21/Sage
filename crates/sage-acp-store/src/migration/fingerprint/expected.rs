use std::sync::OnceLock;

use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use crate::project_migration;

use super::super::{INITIAL, V2, V3, V6, V7, V8, V9, V10, V11, V12, V13, V14, V15, V16, legacy};
use super::{MAX_SCHEMA_VERSION, V10_LEGACY_SESSION_EVENTS, schema_fingerprint};

// An expected fingerprint depends only on the SQL built into this binary, so
// each one is replayed once per process. Every migration step classifies its
// source, and replaying the whole chain each time made opening a fresh
// database quadratic in the schema version.
static EXPECTED: [OnceLock<String>; MAX_SCHEMA_VERSION + 1] =
    [const { OnceLock::new() }; MAX_SCHEMA_VERSION + 1];
static EXPECTED_LEGACY_V10_SESSION_EVENTS: OnceLock<String> = OnceLock::new();

/// Historic fixtures must restore the exact DDL belonging to their version,
/// rather than retaining a table or trigger rewritten by a later migration.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn historical_object_sql(version: u32, kind: &str, name: &str) -> AppResult<String> {
    expected_schema_connection(version)?
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE type=?1 AND name=?2",
            rusqlite::params![kind, name],
            |row| row.get(0),
        )
        .db()
}

pub(super) fn expected_schema_fingerprint(version: u32) -> AppResult<String> {
    let replay = || schema_fingerprint(&expected_schema_connection(version)?);
    match usize::try_from(version)
        .ok()
        .and_then(|index| EXPECTED.get(index))
    {
        Some(slot) => memoized(slot, replay),
        None => replay(),
    }
}

pub(super) fn expected_legacy_v10_session_events_fingerprint() -> AppResult<String> {
    memoized(&EXPECTED_LEGACY_V10_SESSION_EVENTS, || {
        let expected = expected_schema_connection(10)?;
        expected.execute_batch(V10_LEGACY_SESSION_EVENTS).db()?;
        schema_fingerprint(&expected)
    })
}

/// A failed replay is returned and not cached, so the next call retries it.
fn memoized(
    slot: &OnceLock<String>,
    replay: impl FnOnce() -> AppResult<String>,
) -> AppResult<String> {
    if let Some(fingerprint) = slot.get() {
        return Ok(fingerprint.clone());
    }
    let fingerprint = replay()?;
    Ok(slot.get_or_init(|| fingerprint).clone())
}

fn expected_schema_connection(version: u32) -> AppResult<Connection> {
    let mut expected = Connection::open_in_memory().db()?;
    expected.execute_batch(INITIAL).db()?;
    if version >= 2 {
        expected.execute_batch(V2).db()?;
    }
    if version >= 3 {
        expected.execute_batch(V3).db()?;
    }
    if version >= 4 {
        project_migration::migrate(&mut expected)?;
    }
    if version >= 5 {
        let transaction = expected.transaction().db()?;
        legacy::convert(&transaction, 0)?;
        transaction.commit().db()?;
    }
    if version >= 6 {
        expected.execute_batch(V6).db()?;
        expected
            .execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (6, 0)",
                [],
            )
            .db()?;
        expected.pragma_update(None, "user_version", 6).db()?;
    }
    if version >= 7 {
        expected.pragma_update(None, "foreign_keys", "OFF").db()?;
        expected.execute_batch(V7).db()?;
        expected
            .execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (7, 0)",
                [],
            )
            .db()?;
        expected.pragma_update(None, "user_version", 7).db()?;
    }
    if version >= 8 {
        expected.pragma_update(None, "foreign_keys", "OFF").db()?;
        expected.execute_batch(V8).db()?;
        expected
            .execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (8, 0)",
                [],
            )
            .db()?;
        expected.pragma_update(None, "user_version", 8).db()?;
    }
    if version >= 9 {
        expected.pragma_update(None, "foreign_keys", "OFF").db()?;
        expected.execute_batch(V9).db()?;
        expected
            .execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (9, 0)",
                [],
            )
            .db()?;
        expected.pragma_update(None, "user_version", 9).db()?;
    }
    if version >= 10 {
        expected.pragma_update(None, "foreign_keys", "OFF").db()?;
        expected.execute_batch(V10).db()?;
        expected
            .execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (10, 0)",
                [],
            )
            .db()?;
        expected.pragma_update(None, "user_version", 10).db()?;
    }
    if version >= 11 {
        expected.pragma_update(None, "foreign_keys", "OFF").db()?;
        expected.execute_batch(V11).db()?;
        expected
            .execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (11, 0)",
                [],
            )
            .db()?;
        expected.pragma_update(None, "user_version", 11).db()?;
    }
    if version >= 12 {
        expected.pragma_update(None, "foreign_keys", "OFF").db()?;
        expected.execute_batch(V12).db()?;
        expected
            .execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (12, 0)",
                [],
            )
            .db()?;
        expected.pragma_update(None, "user_version", 12).db()?;
    }
    if version >= 13 {
        expected.execute_batch(V13).db()?;
        expected
            .execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (13, 0)",
                [],
            )
            .db()?;
        expected.pragma_update(None, "user_version", 13).db()?;
    }
    if version >= 14 {
        expected.execute_batch(V14).db()?;
        expected
            .execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (14, 0)",
                [],
            )
            .db()?;
        expected.pragma_update(None, "user_version", 14).db()?;
    }
    if version >= 15 {
        expected.execute_batch(V15).db()?;
        expected
            .execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (15, 0)",
                [],
            )
            .db()?;
        expected.pragma_update(None, "user_version", 15).db()?;
    }
    if version >= 16 {
        expected.execute_batch(V16).db()?;
        expected
            .execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (16, 0)",
                [],
            )
            .db()?;
        expected.pragma_update(None, "user_version", 16).db()?;
    }
    if version >= 17 {
        super::super::schema_upgrade::apply_v17_steps(&expected)?;
        expected
            .execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (17, 0)",
                [],
            )
            .db()?;
        expected.pragma_update(None, "user_version", 17).db()?;
    }
    if version >= 18 {
        super::super::schema_upgrade::apply_v18_steps(&expected)?;
        expected
            .execute(
                "INSERT INTO schema_migrations(version, applied_at) VALUES (18, 0)",
                [],
            )
            .db()?;
        expected.pragma_update(None, "user_version", 18).db()?;
    }
    use super::super as mig;
    for (migration_version, sql) in [
        (19, mig::workspace_changes::V19),
        (20, mig::title_provenance::V20),
        (21, mig::session_scope::V21),
        (22, mig::notifications::V22),
        (23, mig::config_choices::V23),
        (
            mig::session_resume_link::VERSION,
            mig::session_resume_link::SQL,
        ),
        (mig::title_source::VERSION, mig::title_source::SQL),
        (
            mig::session_facts_turn_index::VERSION,
            mig::session_facts_turn_index::SQL,
        ),
        (
            mig::operation_terminal_index::VERSION,
            mig::operation_terminal_index::SQL,
        ),
        (
            mig::turn_undo_intent_indexes::VERSION,
            mig::turn_undo_intent_indexes::SQL,
        ),
        (mig::imported_history::VERSION, mig::imported_history::SQL),
        (
            mig::session_capabilities::VERSION,
            mig::session_capabilities::SQL,
        ),
        (
            mig::child_thread_states::VERSION,
            mig::child_thread_states::SQL,
        ),
        (mig::private_projects::VERSION, mig::private_projects::SQL),
        (
            mig::sign_in_evidence_indexes::VERSION,
            mig::sign_in_evidence_indexes::SQL,
        ),
        (mig::agent_file_writes::VERSION, mig::agent_file_writes::SQL),
        (
            mig::catalog_capabilities::VERSION,
            mig::catalog_capabilities::SQL,
        ),
        (
            mig::turn_usage_limit_reset::VERSION,
            mig::turn_usage_limit_reset::SQL,
        ),
        (
            mig::delegation_and_limits::VERSION,
            mig::delegation_and_limits::SQL,
        ),
        (
            mig::item_updated_index::VERSION,
            mig::item_updated_index::SQL,
        ),
        (
            mig::turn_app_closed_reason::VERSION,
            mig::turn_app_closed_reason::SQL,
        ),
        (
            mig::chat_project_move_guard::VERSION,
            mig::chat_project_move_guard::SQL,
        ),
        (
            mig::fork_rebind_identity_guard::VERSION,
            mig::fork_rebind_identity_guard::SQL,
        ),
        (
            mig::delegation_delivery::VERSION,
            mig::delegation_delivery::SQL,
        ),
    ] {
        if version >= migration_version {
            let needs_legacy_alter = matches!(
                migration_version,
                super::super::delegation_and_limits::VERSION
                    | super::super::delegation_delivery::VERSION
            );
            if needs_legacy_alter {
                expected
                    .pragma_update(None, "legacy_alter_table", true)
                    .db()?;
            }
            let batch_result = expected.execute_batch(sql).db();
            if needs_legacy_alter {
                let _ = expected.pragma_update(None, "legacy_alter_table", false);
            }
            batch_result?;
            expected
                .execute(
                    "INSERT INTO schema_migrations(version, applied_at) VALUES (?1, 0)",
                    [migration_version],
                )
                .db()?;
            expected
                .pragma_update(None, "user_version", migration_version)
                .db()?;
        }
    }
    Ok(expected)
}
