use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;

use super::SettingsStore;

pub const MAX_SITE_PERMISSIONS: usize = 256;
pub const MAX_SITE_ORIGIN_BYTES: usize = 512;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS browser_site_permissions (
           origin TEXT NOT NULL CHECK (length(origin) BETWEEN 8 AND 512),
           kind TEXT NOT NULL CHECK (kind IN
             ('camera', 'microphone', 'geolocation', 'notifications', 'clipboardRead')),
           decision TEXT NOT NULL CHECK (decision IN ('allow', 'deny')),
           PRIMARY KEY (origin, kind)
         ) STRICT, WITHOUT ROWID;",
        )
        .db()?;
    Ok(())
}

impl SettingsStore {
    pub fn browser_site_permissions_raw(&self) -> AppResult<Vec<(String, String, String)>> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut statement = connection
            .prepare(
                "SELECT origin, kind, decision FROM browser_site_permissions
             ORDER BY origin, kind LIMIT ?1",
            )
            .db()?;
        let rows = statement
            .query_map(params![MAX_SITE_PERMISSIONS as i64], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .db()?;
        let mut saved = Vec::new();
        for row in rows {
            saved.push(row.db()?);
        }
        Ok(saved)
    }

    pub fn put_browser_site_permission_raw(
        &self,
        origin: &str,
        kind: &str,
        decision: &str,
    ) -> AppResult<()> {
        if origin.len() > MAX_SITE_ORIGIN_BYTES {
            return Err(AppError::InvalidRequest("site origin is too long".into()));
        }
        let mut connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let transaction = connection.transaction().db()?;
        let exists = transaction
            .query_row(
                "SELECT 1 FROM browser_site_permissions WHERE origin = ?1 AND kind = ?2",
                params![origin, kind],
                |_| Ok(()),
            )
            .optional()
            .db()?
            .is_some();
        if !exists {
            let count: i64 = transaction
                .query_row("SELECT COUNT(*) FROM browser_site_permissions", [], |row| {
                    row.get(0)
                })
                .db()?;
            if count >= MAX_SITE_PERMISSIONS as i64 {
                return Err(AppError::ResourceLimit(format!(
                    "Sage keeps at most {MAX_SITE_PERMISSIONS} site permissions"
                )));
            }
        }
        transaction
            .execute(
                "INSERT INTO browser_site_permissions(origin, kind, decision) VALUES (?1, ?2, ?3)
             ON CONFLICT(origin, kind) DO UPDATE SET decision = excluded.decision",
                params![origin, kind, decision],
            )
            .db()?;
        transaction.commit().db()?;
        Ok(())
    }

    pub fn delete_browser_site_permission_raw(&self, origin: &str, kind: &str) -> AppResult<bool> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(connection
            .execute(
                "DELETE FROM browser_site_permissions WHERE origin = ?1 AND kind = ?2",
                params![origin, kind],
            )
            .db()?
            > 0)
    }

    pub fn clear_browser_site_permissions(&self) -> AppResult<()> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute("DELETE FROM browser_site_permissions", [])
            .db()?;
        Ok(())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn break_browser_site_permissions_for_tests(&self) {
        self.0
            .lock()
            .unwrap()
            .execute_batch("DROP TABLE browser_site_permissions;")
            .unwrap();
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn insert_browser_site_permission_row_for_tests(
        &self,
        origin: &str,
        kind: &str,
        decision: &str,
    ) -> Result<usize, rusqlite::Error> {
        self.0.lock().unwrap().execute(
            "INSERT INTO browser_site_permissions(origin, kind, decision) VALUES (?1, ?2, ?3)",
            params![origin, kind, decision],
        )
    }
}
