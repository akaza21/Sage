use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::SettingsStore;

pub(crate) const CDP_AUDIT_ROWS: i64 = 5_000;
const OMITTED: &str = "[omitted]";

pub const ALLOWED_CDP_METHODS: &[&str] = &[
    "Runtime.evaluate",
    "Runtime.getHeapUsage",
    "Page.navigate",
    "Page.reload",
    "Page.stopLoading",
    "Page.getFrameTree",
    "Page.getNavigationHistory",
    "Page.getLayoutMetrics",
    "Page.captureScreenshot",
];

pub struct CdpAuditRecord<'a> {
    pub session_id: &'a str,
    pub tab_id: u64,
    pub origin: &'a str,
    pub method: &'a str,
    pub params_bytes: usize,
    pub result_bytes: Option<usize>,
    pub outcome: &'a str,
    pub is_grant_event: bool,
}

const AUDIT_TABLE: &str = "CREATE TABLE IF NOT EXISTS browser_cdp_audit (
           id INTEGER PRIMARY KEY,
           at_ms INTEGER NOT NULL CHECK (at_ms >= 0),
           session_id TEXT NOT NULL CHECK (length(session_id) BETWEEN 1 AND 128),
           tab_id INTEGER NOT NULL CHECK (tab_id >= 0),
           origin TEXT NOT NULL CHECK (length(origin) <= 2048),
           method TEXT NOT NULL CHECK (length(method) BETWEEN 1 AND 128),
           params_preview TEXT NOT NULL CHECK (length(CAST(params_preview AS BLOB)) <= 512),
           params_bytes INTEGER NOT NULL CHECK (params_bytes >= 0),
           result_bytes INTEGER CHECK (result_bytes IS NULL OR result_bytes >= 0),
           outcome TEXT NOT NULL CHECK (outcome IN
             ('granted', 'revoked', 'sent', 'ok', 'denied', 'blocked', 'capacity', 'unavailable', 'outcomeUnknown'))
         ) STRICT;";

const AUDIT_SCHEMA_VERSION: i64 = 3;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS browser_developer_mode (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           enabled INTEGER NOT NULL CHECK (enabled IN (0, 1))
         ) STRICT;",
        )
        .db()?;
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS browser_cdp_audit_schema (
           singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
           version INTEGER NOT NULL CHECK (version >= 1)
         ) STRICT;",
        )
        .db()?;
    let recorded: Option<i64> = connection
        .query_row(
            "SELECT version FROM browser_cdp_audit_schema WHERE singleton = 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .db()?;
    let table_exists: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'browser_cdp_audit')",
            [],
            |row| row.get(0),
        )
        .db()?;
    let version = recorded.unwrap_or(if table_exists { 1 } else { 0 });
    if version == 1 || version == 2 {
        rebuild_audit(connection)?;
    }
    connection.execute_batch(AUDIT_TABLE).db()?;
    connection
        .execute(
            "INSERT INTO browser_cdp_audit_schema(singleton, version) VALUES (1, ?1)
         ON CONFLICT(singleton) DO UPDATE SET version = excluded.version",
            params![AUDIT_SCHEMA_VERSION],
        )
        .db()?;
    Ok(())
}

fn session_fingerprint(session: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(session.as_bytes()))
}

fn safe_origin(origin: &str) -> String {
    url::Url::parse(origin)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .map(|url| url.origin().ascii_serialization())
        .filter(|origin| origin.len() <= 2048)
        .unwrap_or_default()
}

fn safe_method(method: &str, grant_event: bool) -> &str {
    if grant_event {
        return "Grant";
    }
    if ALLOWED_CDP_METHODS.contains(&method) {
        method
    } else {
        "[unrecognized]"
    }
}

fn rebuild_audit(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(&format!(
            "ALTER TABLE browser_cdp_audit RENAME TO browser_cdp_audit_old; {AUDIT_TABLE}"
        ))
        .db()?;
    let mut statement = connection
        .prepare(
            "SELECT id, at_ms, session_id, tab_id, origin, method, params_bytes, result_bytes, outcome
         FROM browser_cdp_audit_old ORDER BY id DESC LIMIT ?1",
        )
        .db()?;
    let mut rows = statement.query(params![CDP_AUDIT_ROWS]).db()?;
    while let Some(row) = rows.next().db()? {
        let session: String = row.get(2).db()?;
        let origin: String = row.get(4).db()?;
        let method: String = row.get(5).db()?;
        connection
            .execute(
                "INSERT INTO browser_cdp_audit(id, at_ms, session_id, tab_id, origin, method,
              params_preview, params_bytes, result_bytes, outcome) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![
                    row.get::<_, i64>(0).db()?,
                    row.get::<_, i64>(1).db()?,
                    session_fingerprint(&session),
                    row.get::<_, i64>(3).db()?,
                    safe_origin(&origin),
                    safe_method(&method, false),
                    OMITTED,
                    row.get::<_, i64>(6).db()?,
                    row.get::<_, Option<i64>>(7).db()?,
                    row.get::<_, String>(8).db()?
                ],
            )
            .db()?;
    }
    drop(rows);
    drop(statement);
    connection
        .execute_batch("DROP TABLE browser_cdp_audit_old;")
        .db()?;
    Ok(())
}

impl SettingsStore {
    pub fn browser_developer_mode(&self) -> AppResult<bool> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(connection
            .query_row(
                "SELECT enabled FROM browser_developer_mode WHERE singleton = 1",
                [],
                |row| row.get::<_, bool>(0),
            )
            .optional()
            .db()?
            .unwrap_or(false))
    }

    pub fn set_browser_developer_mode(&self, enabled: bool) -> AppResult<bool> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO browser_developer_mode(singleton, enabled) VALUES (1, ?1)
             ON CONFLICT(singleton) DO UPDATE SET enabled = excluded.enabled",
                params![enabled],
            )
            .db()?;
        Ok(enabled)
    }

    pub fn record_cdp_audit_record(&self, entry: &CdpAuditRecord<'_>, at_ms: i64) -> AppResult<()> {
        let mut connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let transaction = connection.transaction().db()?;
        transaction
            .execute(
                "INSERT INTO browser_cdp_audit(at_ms, session_id, tab_id, origin, method,
               params_preview, params_bytes, result_bytes, outcome)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    at_ms,
                    session_fingerprint(entry.session_id),
                    i64::try_from(entry.tab_id).unwrap_or(i64::MAX),
                    safe_origin(entry.origin),
                    safe_method(entry.method, entry.is_grant_event),
                    OMITTED,
                    i64::try_from(entry.params_bytes).unwrap_or(i64::MAX),
                    entry
                        .result_bytes
                        .map(|bytes| i64::try_from(bytes).unwrap_or(i64::MAX)),
                    entry.outcome,
                ],
            )
            .db()?;
        transaction
            .execute(
                "DELETE FROM browser_cdp_audit WHERE id <= (SELECT max(id) FROM browser_cdp_audit) - ?1",
                params![CDP_AUDIT_ROWS],
            )
            .db()?;
        transaction.commit().db()?;
        Ok(())
    }
}
