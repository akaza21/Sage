use std::{fs, path::Path};

use rusqlite::Connection;
use sage_core::{error::AppResult, limits::LIMITS};
use sage_db::{error::SqliteResultExt, query::Query};

use super::{exists, fingerprint::SchemaClass, invalid, limit, paths::with_suffix};

pub(super) const ITEM_BYTES: usize = LIMITS.wire.normalized_item_bytes as usize;
pub(super) const ITEMS_PER_TURN: usize = LIMITS.migration.legacy_items_per_turn as usize;
pub(super) const BYTES_PER_TURN: usize = LIMITS.migration.legacy_bytes_per_turn as usize;
pub(super) const MANIFEST_BYTES: u64 = LIMITS.migration.manifest_bytes_each;
pub(super) const LIVE_SQLITE_BYTES: u64 = LIMITS.migration.live_sqlite_bytes;
pub(super) const TEMP_SQLITE_BYTES: u64 = LIMITS.migration.backup_or_temporary_bytes;
pub(super) const WAL_HARD_BYTES: u64 = LIMITS.migration.wal_hard_stop_bytes;
pub(super) const JOURNAL_BYTES: u64 = LIMITS.migration.journal_size_limit_bytes;
pub(super) const SIDE_FILES_BYTES: u64 = LIMITS.migration.shm_and_manifest_bytes;
pub(super) const MIGRATION_FREE_BYTES: u64 = LIMITS.migration.migration_free_bytes;

const SESSION_PAYLOAD_BYTES: i64 = LIMITS.migration.legacy_payload_bytes_per_session as i64;

#[derive(Clone, Copy)]
pub(super) struct RowLimit {
    pub(super) table: &'static str,
    pub(super) rows: i64,
    owner: Option<&'static str>,
    pub(super) rows_per_owner: i64,
}

#[derive(Clone, Copy)]
pub(super) struct LegacyLimits {
    pub(super) tables: [RowLimit; 6],
    pub(super) session_metadata_bytes: i64,
    pub(super) payload_bytes: i64,
}

const fn rows(
    table: &'static str,
    rows: i64,
    owner: Option<&'static str>,
    rows_per_owner: i64,
) -> RowLimit {
    RowLimit {
        table,
        rows,
        owner,
        rows_per_owner,
    }
}

pub(super) const LEGACY_LIMITS: LegacyLimits = LegacyLimits {
    tables: [
        rows(
            "projects",
            LIMITS.migration.legacy_projects as i64,
            None,
            LIMITS.migration.legacy_projects as i64,
        ),
        rows(
            "project_roots",
            LIMITS.migration.legacy_roots as i64,
            Some("project_id"),
            LIMITS.migration.legacy_roots_per_project as i64,
        ),
        rows(
            "workbench_tabs",
            LIMITS.migration.legacy_tabs as i64,
            Some("project_id"),
            LIMITS.migration.legacy_tabs_per_project as i64,
        ),
        rows(
            "editor_buffers",
            LIMITS.migration.legacy_buffers as i64,
            Some("project_id"),
            LIMITS.migration.legacy_buffers_per_project as i64,
        ),
        rows(
            "agent_sessions",
            LIMITS.migration.legacy_sessions as i64,
            Some("chat_tab_id"),
            LIMITS.migration.legacy_sessions_per_chat as i64,
        ),
        rows(
            "session_events",
            LIMITS.migration.legacy_events as i64,
            Some("session_id"),
            LIMITS.migration.legacy_events_per_session as i64,
        ),
    ],
    session_metadata_bytes: LIMITS.migration.legacy_session_metadata_bytes as i64,
    payload_bytes: LIMITS.migration.legacy_payload_bytes_global as i64,
};

pub(super) fn preflight_original_schema(
    connection: &Connection,
    live: &Path,
    schema: SchemaClass,
) -> AppResult<()> {
    if !schema.requires_retained_backup() {
        return invalid("backup source does not require an original-schema backup");
    }
    verify_file_envelope(live)?;
    if schema.is_legacy() {
        preflight(connection, &LEGACY_LIMITS)?;
    } else if schema == SchemaClass::V10LegacySessionEvents
        && exists(connection, "SELECT 1 FROM session_events")?
    {
        return invalid("historical v10 session events must be empty before migration");
    }
    Ok(())
}

/// Checks a v1 to v4 database and tells how many bytes of session metadata and payload it has.
pub(super) fn preflight(connection: &Connection, limits: &LegacyLimits) -> AppResult<(i64, i64)> {
    for bound in &limits.tables {
        if connection.table_exists(None, bound.table).db()? {
            check_rows(connection, bound)?;
        }
    }
    let metadata = connection.one(
        "SELECT COALESCE(SUM(
           octet_length(id) + octet_length(project_id) + octet_length(chat_tab_id)
           + octet_length(harness_id) + COALESCE(octet_length(harness_version), 0)
           + COALESCE(octet_length(model_id), 0)
           + COALESCE(octet_length(external_session_id), 0)
         ), 0) FROM agent_sessions",
        [],
        |row| row.get(0),
    )?;
    if metadata > limits.session_metadata_bytes {
        return limit("legacy session metadata exceeds 16 MiB");
    }
    let payload = connection.one(
        "SELECT COALESCE(SUM(octet_length(payload_json)), 0) FROM session_events",
        [],
        |row| row.get(0),
    )?;
    if payload > limits.payload_bytes {
        return limit("legacy payloads exceed 256 MiB");
    }
    if exists(
        connection,
        &format!(
            "SELECT 1 FROM session_events GROUP BY session_id
             HAVING SUM(octet_length(payload_json)) > {SESSION_PAYLOAD_BYTES}"
        ),
    )? {
        return limit("a legacy session payload exceeds 64 MiB");
    }
    if exists(
        connection,
        &format!(
            "SELECT 1 FROM session_events
             WHERE octet_length(id) NOT BETWEEN 1 AND 512
                OR octet_length(payload_json) > {ITEM_BYTES}"
        ),
    )? {
        return limit("a legacy event violates its ID or 256 KiB payload bound");
    }
    if exists(
        connection,
        "SELECT 1 FROM agent_sessions s
         LEFT JOIN workbench_tabs t ON t.id = s.chat_tab_id
         WHERE t.id IS NULL OR t.kind <> 'chat' OR t.project_id <> s.project_id
            OR octet_length(s.id) NOT BETWEEN 1 AND 512
            OR octet_length(s.harness_id) NOT BETWEEN 1 AND 512
            OR octet_length(s.harness_version) NOT BETWEEN 1 AND 512
            OR octet_length(s.model_id) NOT BETWEEN 1 AND 512
            OR octet_length(s.external_session_id) NOT BETWEEN 1 AND 512
            OR (SELECT COALESCE(MAX(e.sequence), 0) <> s.last_committed_sequence
                    OR COUNT(*) <> s.last_committed_sequence
                    OR MIN(e.sequence) <= 0
                FROM session_events e WHERE e.session_id = s.id)",
    )? {
        return invalid("legacy session ownership or sequence metadata is corrupt");
    }
    super::legacy_project::preflight(connection)?;
    Ok((metadata, payload))
}

fn check_rows(connection: &Connection, bound: &RowLimit) -> AppResult<()> {
    let RowLimit {
        table,
        rows,
        owner,
        rows_per_owner,
    } = bound;
    if exists(
        connection,
        &format!("SELECT 1 FROM {table} LIMIT 1 OFFSET {rows}"),
    )? {
        return limit(&format!("legacy {table} exceeds its {rows}-row limit"));
    }
    let Some(owner) = owner else {
        return Ok(());
    };
    if exists(
        connection,
        &format!("SELECT 1 FROM {table} GROUP BY {owner} HAVING COUNT(*) > {rows_per_owner}"),
    )? {
        return limit(&format!(
            "legacy {table} exceeds its {rows_per_owner}-row per-owner limit"
        ));
    }
    Ok(())
}

pub(super) fn verify_file_envelope(live: &Path) -> AppResult<()> {
    if fs::metadata(live)?.len() > LIVE_SQLITE_BYTES {
        return limit("live SQLite image exceeds 1 GiB");
    }
    if sidecar_len(live, "-wal")? > WAL_HARD_BYTES {
        return limit("live WAL exceeds the 32 MiB hard stop");
    }
    if sidecar_len(live, "-shm")?.saturating_add(4 * MANIFEST_BYTES) > SIDE_FILES_BYTES {
        return limit("SQLite SHM and migration manifests exceed 1 MiB");
    }
    Ok(())
}

fn sidecar_len(live: &Path, suffix: &str) -> AppResult<u64> {
    match fs::metadata(with_suffix(live, suffix)?) {
        Ok(metadata) => Ok(metadata.len()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(error) => Err(error.into()),
    }
}
