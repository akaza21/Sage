use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;

use super::SettingsStore;
use sage_browser::site_permissions::{Decision, PermissionKind, SitePermissionStore};
pub use sage_browser::site_permissions::{MAX_SITE_ORIGIN_BYTES, MAX_SITE_PERMISSIONS};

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

fn kind_text(kind: PermissionKind) -> &'static str {
    match kind {
        PermissionKind::Camera => "camera",
        PermissionKind::Microphone => "microphone",
        PermissionKind::Geolocation => "geolocation",
        PermissionKind::Notifications => "notifications",
        PermissionKind::ClipboardRead => "clipboardRead",
    }
}

fn kind_from_text(text: &str) -> Option<PermissionKind> {
    Some(match text {
        "camera" => PermissionKind::Camera,
        "microphone" => PermissionKind::Microphone,
        "geolocation" => PermissionKind::Geolocation,
        "notifications" => PermissionKind::Notifications,
        "clipboardRead" => PermissionKind::ClipboardRead,
        _ => return None,
    })
}

fn decision_text(decision: Decision) -> &'static str {
    match decision {
        Decision::Allow => "allow",
        Decision::Deny => "deny",
    }
}

fn decision_from_text(text: &str) -> Option<Decision> {
    match text {
        "allow" => Some(Decision::Allow),
        "deny" => Some(Decision::Deny),
        _ => None,
    }
}

impl SettingsStore {
    pub fn browser_site_permissions(&self) -> AppResult<Vec<(String, PermissionKind, Decision)>> {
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
            let (origin, kind, decision) = row.db()?;
            if let (Some(kind), Some(decision)) =
                (kind_from_text(&kind), decision_from_text(&decision))
            {
                saved.push((origin, kind, decision));
            }
        }
        Ok(saved)
    }

    pub fn put_browser_site_permission(
        &self,
        origin: &str,
        kind: PermissionKind,
        decision: Decision,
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
                params![origin, kind_text(kind)],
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
                params![origin, kind_text(kind), decision_text(decision)],
            )
            .db()?;
        transaction.commit().db()?;
        Ok(())
    }

    pub fn delete_browser_site_permission(
        &self,
        origin: &str,
        kind: PermissionKind,
    ) -> AppResult<bool> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(connection
            .execute(
                "DELETE FROM browser_site_permissions WHERE origin = ?1 AND kind = ?2",
                params![origin, kind_text(kind)],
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

    #[cfg(test)]
    pub(crate) fn break_browser_site_permissions_for_tests(&self) {
        self.0
            .lock()
            .unwrap()
            .execute_batch("DROP TABLE browser_site_permissions;")
            .unwrap();
    }
}

impl SitePermissionStore for SettingsStore {
    fn saved(&self) -> Result<Vec<(String, PermissionKind, Decision)>, String> {
        self.browser_site_permissions()
            .map_err(|error| error.to_string())
    }

    fn put(&self, origin: &str, kind: PermissionKind, decision: Decision) -> Result<(), String> {
        self.put_browser_site_permission(origin, kind, decision)
            .map_err(|error| error.to_string())
    }

    fn delete(&self, origin: &str, kind: PermissionKind) -> Result<(), String> {
        self.delete_browser_site_permission(origin, kind)
            .map(drop)
            .map_err(|error| error.to_string())
    }

    fn clear(&self) -> Result<(), String> {
        self.clear_browser_site_permissions()
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
#[path = "browser_site_permissions_tests.rs"]
mod tests;
