use std::{
    path::Path,
    sync::{Arc, Mutex},
};

use rusqlite::{Connection, OptionalExtension, params};
use url::Url;

use super::types::{
    MAX_KEEP_ALIVE, MAX_PINNED_APPS, PinnedAppAccess, PinnedAppIconKind, PinnedAppPatch,
    PinnedAppRecord, PinnedAppScope, canonical_origin, now_millis, sanitize_title, validate_icon,
};

const SCHEMA_VERSION: i64 = 1;

#[derive(Clone)]
pub(crate) struct PinnedAppStore {
    connection: Arc<Mutex<Connection>>,
}

impl PinnedAppStore {
    pub(crate) fn open(path: &Path) -> Self {
        let connection =
            open_connection(path.to_str().unwrap_or(":memory:")).unwrap_or_else(|error| {
                tracing::warn!("pinned browser apps store fallback to memory: {error}");
                open_connection(":memory:").expect("in-memory sqlite")
            });
        Self {
            connection: Arc::new(Mutex::new(connection)),
        }
    }

    #[cfg(test)]
    pub(crate) fn in_memory() -> Self {
        Self {
            connection: Arc::new(Mutex::new(
                open_connection(":memory:").expect("in-memory sqlite"),
            )),
        }
    }

    pub(crate) fn list_for_project(
        &self,
        project_id: Option<&str>,
    ) -> Result<Vec<PinnedAppRecord>, String> {
        let conn = self.connection.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT id,title,url,allowed_origin,icon_kind,icon_value,scope,project_id,
                        agent_access,keep_alive,sort_order,last_active_at,created_at
                 FROM pinned_browser_apps
                 WHERE scope = 'global' OR (?1 IS NOT NULL AND project_id = ?1)
                 ORDER BY sort_order ASC, created_at ASC
                 LIMIT ?2",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![project_id, MAX_PINNED_APPS as i64], decode_row)
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub(crate) fn get(&self, app_id: &str) -> Result<Option<PinnedAppRecord>, String> {
        let conn = self.connection.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT id,title,url,allowed_origin,icon_kind,icon_value,scope,project_id,
                    agent_access,keep_alive,sort_order,last_active_at,created_at
             FROM pinned_browser_apps WHERE id = ?1",
            params![app_id],
            decode_row,
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    pub(crate) fn insert(&self, mut record: PinnedAppRecord) -> Result<PinnedAppRecord, String> {
        let mut conn = self.connection.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let count: i64 = tx
            .query_row("SELECT COUNT(*) FROM pinned_browser_apps", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if count >= MAX_PINNED_APPS as i64 {
            return Err(format!("pinned app limit ({MAX_PINNED_APPS}) reached"));
        }
        if record.keep_alive {
            let keep_count: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM pinned_browser_apps WHERE keep_alive = 1",
                    [],
                    |r| r.get(0),
                )
                .map_err(|e| e.to_string())?;
            if keep_count >= MAX_KEEP_ALIVE as i64 {
                return Err(format!(
                    "at most {MAX_KEEP_ALIVE} pinned apps can stay keep-alive"
                ));
            }
        }
        let next_order: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM pinned_browser_apps",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        record.sort_order = next_order;
        tx.execute(
            "INSERT INTO pinned_browser_apps (
               id,title,url,allowed_origin,icon_kind,icon_value,scope,project_id,
               agent_access,keep_alive,sort_order,last_active_at,created_at
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            params![
                record.id,
                record.title,
                record.url,
                record.allowed_origin,
                record.icon_kind.as_str(),
                record.icon_value,
                record.scope.as_str(),
                record.project_id,
                record.agent_access.as_str(),
                i64::from(record.keep_alive),
                record.sort_order,
                record.last_active_at,
                record.created_at,
            ],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(record)
    }

    pub(crate) fn update(
        &self,
        app_id: &str,
        patch: PinnedAppPatch,
    ) -> Result<PinnedAppRecord, String> {
        let mut conn = self.connection.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let mut current = tx
            .query_row(
                "SELECT id,title,url,allowed_origin,icon_kind,icon_value,scope,project_id,
                        agent_access,keep_alive,sort_order,last_active_at,created_at
                 FROM pinned_browser_apps WHERE id = ?1",
                params![app_id],
                decode_row,
            )
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or("pinned app not found")?;
        if let Some(title) = patch.title {
            let fallback = Url::parse(&current.url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_owned))
                .unwrap_or_else(|| "App".into());
            current.title = sanitize_title(&title, &fallback);
        }
        if let Some(kind) = patch.icon_kind {
            current.icon_kind = kind;
        }
        if let Some(value) = patch.icon_value {
            current.icon_value = validate_icon(current.icon_kind, value)?;
        }
        if let Some(scope) = patch.scope {
            current.scope = scope;
            if scope == PinnedAppScope::Global {
                current.project_id = None;
            }
        }
        if let Some(project_id) = patch.project_id {
            current.project_id = if current.scope == PinnedAppScope::Project {
                project_id
            } else {
                None
            };
        }
        if current.scope == PinnedAppScope::Project && current.project_id.is_none() {
            return Err("project-scoped pinned app requires a projectId".into());
        }
        if let Some(access) = patch.agent_access {
            current.agent_access = access;
        }
        if let Some(keep_alive) = patch.keep_alive {
            if keep_alive && !current.keep_alive {
                let keep_count: i64 = tx
                    .query_row(
                        "SELECT COUNT(*) FROM pinned_browser_apps WHERE keep_alive = 1 AND id != ?1",
                        params![app_id],
                        |r| r.get(0),
                    )
                    .map_err(|e| e.to_string())?;
                if keep_count >= MAX_KEEP_ALIVE as i64 {
                    return Err(format!(
                        "at most {MAX_KEEP_ALIVE} pinned apps can stay keep-alive"
                    ));
                }
            }
            current.keep_alive = keep_alive;
        }
        tx.execute(
            "UPDATE pinned_browser_apps
             SET title=?2, icon_kind=?3, icon_value=?4, scope=?5, project_id=?6,
                 agent_access=?7, keep_alive=?8
             WHERE id=?1",
            params![
                current.id,
                current.title,
                current.icon_kind.as_str(),
                current.icon_value,
                current.scope.as_str(),
                current.project_id,
                current.agent_access.as_str(),
                i64::from(current.keep_alive),
            ],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(current)
    }

    pub(crate) fn reorder(&self, ordered_ids: &[String]) -> Result<(), String> {
        if ordered_ids.len() > MAX_PINNED_APPS {
            return Err("too many pinned app IDs".into());
        }
        let mut conn = self.connection.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        for (index, id) in ordered_ids.iter().enumerate() {
            tx.execute(
                "UPDATE pinned_browser_apps SET sort_order = ?2 WHERE id = ?1",
                params![id, index as i64],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())
    }

    pub(crate) fn touch_active(
        &self,
        app_id: &str,
        url: Option<&str>,
        favicon: Option<&str>,
    ) -> Result<(), String> {
        let conn = self.connection.lock().map_err(|e| e.to_string())?;
        let now = now_millis();
        let existing: Option<(String, String)> = conn
            .query_row(
                "SELECT allowed_origin, icon_kind FROM pinned_browser_apps WHERE id = ?1",
                params![app_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some((allowed_origin, icon_kind)) = existing else {
            return Ok(());
        };
        let next_url = url.filter(|u| {
            canonical_origin(u)
                .map(|(_, origin)| origin == allowed_origin)
                .unwrap_or(false)
        });
        let next_favicon = if icon_kind == "favicon" || icon_kind == "monogram" {
            favicon
                .and_then(|f| validate_icon(PinnedAppIconKind::Favicon, Some(f.to_owned())).ok())
                .flatten()
        } else {
            None
        };
        conn.execute(
            "UPDATE pinned_browser_apps
             SET last_active_at = ?2,
                 url = COALESCE(?3, url),
                 icon_kind = CASE WHEN ?4 IS NOT NULL THEN 'favicon' ELSE icon_kind END,
                 icon_value = COALESCE(?4, icon_value)
             WHERE id = ?1",
            params![app_id, now, next_url, next_favicon],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub(crate) fn delete(&self, app_id: &str) -> Result<bool, String> {
        let conn = self.connection.lock().map_err(|e| e.to_string())?;
        let changed = conn
            .execute(
                "DELETE FROM pinned_browser_apps WHERE id = ?1",
                params![app_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(changed > 0)
    }
}

fn open_connection(path: &str) -> rusqlite::Result<Connection> {
    let mut conn = Connection::open(path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "busy_timeout", 5_000)?;
    let tx = conn.transaction()?;
    let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version < SCHEMA_VERSION {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS pinned_browser_apps (
               id TEXT PRIMARY KEY,
               title TEXT NOT NULL CHECK (length(title) BETWEEN 1 AND 512),
               url TEXT NOT NULL CHECK (length(url) BETWEEN 1 AND 2048),
               allowed_origin TEXT NOT NULL CHECK (length(allowed_origin) BETWEEN 1 AND 512),
               icon_kind TEXT NOT NULL CHECK (icon_kind IN ('favicon','builtin','monogram')),
               icon_value TEXT,
               scope TEXT NOT NULL CHECK (scope IN ('global','project')),
               project_id TEXT,
               agent_access TEXT NOT NULL CHECK (agent_access IN ('off','read_only','interactive')),
               keep_alive INTEGER NOT NULL DEFAULT 0 CHECK (keep_alive IN (0, 1)),
               sort_order INTEGER NOT NULL,
               last_active_at INTEGER NOT NULL,
               created_at INTEGER NOT NULL
             ) STRICT;
             CREATE INDEX IF NOT EXISTS idx_pinned_apps_order
               ON pinned_browser_apps(sort_order, created_at);",
        )?;
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    }
    tx.commit()?;
    Ok(conn)
}

fn decode_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PinnedAppRecord> {
    let icon_kind_raw: String = row.get(4)?;
    let scope_raw: String = row.get(6)?;
    let access_raw: String = row.get(8)?;
    let keep_alive_int: i64 = row.get(9)?;
    Ok(PinnedAppRecord {
        id: row.get(0)?,
        title: row.get(1)?,
        url: row.get(2)?,
        allowed_origin: row.get(3)?,
        icon_kind: PinnedAppIconKind::parse(&icon_kind_raw).unwrap_or(PinnedAppIconKind::Monogram),
        icon_value: row.get(5)?,
        scope: PinnedAppScope::parse(&scope_raw).unwrap_or(PinnedAppScope::Global),
        project_id: row.get(7)?,
        agent_access: PinnedAppAccess::parse(&access_raw).unwrap_or(PinnedAppAccess::ReadOnly),
        keep_alive: keep_alive_int != 0,
        sort_order: row.get(10)?,
        last_active_at: row.get(11)?,
        created_at: row.get(12)?,
    })
}

#[cfg(test)]
mod tests {
    use super::super::types::default_access_for_url;
    use super::*;

    fn sample(id: &str, url: &str) -> PinnedAppRecord {
        let (parsed, origin) = canonical_origin(url).unwrap();
        let now = now_millis();
        PinnedAppRecord {
            id: id.into(),
            title: "Sample".into(),
            url: parsed.to_string(),
            allowed_origin: origin,
            icon_kind: PinnedAppIconKind::Monogram,
            icon_value: Some("SA".into()),
            scope: PinnedAppScope::Global,
            project_id: None,
            agent_access: default_access_for_url(&parsed),
            keep_alive: false,
            sort_order: 0,
            last_active_at: now,
            created_at: now,
        }
    }

    #[test]
    fn crud_scope_filtering_and_sensitive_origin_defaults() {
        let store = PinnedAppStore::in_memory();
        let gh = store
            .insert(sample("app_gh", "https://github.com/pulls"))
            .unwrap();
        assert_eq!(gh.agent_access, PinnedAppAccess::ReadOnly);

        let google_auth = store
            .insert(sample("app_auth", "https://accounts.google.com/signin"))
            .unwrap();
        assert_eq!(google_auth.agent_access, PinnedAppAccess::Off);

        let mut proj = sample("app_jira", "https://acme.atlassian.net/jira");
        proj.scope = PinnedAppScope::Project;
        proj.project_id = Some("proj-1".into());
        store.insert(proj).unwrap();

        assert_eq!(store.list_for_project(Some("proj-1")).unwrap().len(), 3);
        assert_eq!(store.list_for_project(Some("proj-2")).unwrap().len(), 2);

        store
            .reorder(&["app_jira".into(), "app_gh".into(), "app_auth".into()])
            .unwrap();
        let ordered = store.list_for_project(Some("proj-1")).unwrap();
        assert_eq!(ordered[0].id, "app_jira");

        assert!(store.delete("app_auth").unwrap());
        assert!(store.get("app_auth").unwrap().is_none());
    }

    #[test]
    fn keep_alive_override_is_capped_at_two() {
        let store = PinnedAppStore::in_memory();
        for idx in 1..=3 {
            let mut rec = sample(&format!("app_{idx}"), "https://example.com/");
            rec.keep_alive = idx <= 2;
            store.insert(rec).unwrap();
        }
        let err = store.update(
            "app_3",
            PinnedAppPatch {
                keep_alive: Some(true),
                ..Default::default()
            },
        );
        assert!(err.is_err());
    }

    #[test]
    fn touch_active_updates_same_origin_url_and_ignores_cross_origin_redirects() {
        let store = PinnedAppStore::in_memory();
        store
            .insert(sample("app_mail", "https://mail.google.com/mail/u/0/"))
            .unwrap();
        let valid_png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB";
        store
            .touch_active(
                "app_mail",
                Some("https://mail.google.com/mail/u/0/#inbox"),
                Some(valid_png),
            )
            .unwrap();
        let updated = store.get("app_mail").unwrap().unwrap();
        assert_eq!(updated.url, "https://mail.google.com/mail/u/0/#inbox");
        assert_eq!(updated.icon_kind, PinnedAppIconKind::Favicon);
        assert_eq!(updated.icon_value.as_deref(), Some(valid_png));

        store
            .touch_active(
                "app_mail",
                Some("https://accounts.google.com/ServiceLogin"),
                Some("not-a-png"),
            )
            .unwrap();
        let after_sso = store.get("app_mail").unwrap().unwrap();
        assert_eq!(after_sso.url, "https://mail.google.com/mail/u/0/#inbox");
        assert_eq!(after_sso.icon_value.as_deref(), Some(valid_png));
    }
}
