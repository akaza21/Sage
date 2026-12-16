use rusqlite::{Connection, OptionalExtension, Transaction, params, params_from_iter};
use serde::{Deserialize, Serialize};

pub(crate) const MAX_VISITS: i64 = 10_000;
pub(crate) const RETENTION_MS: i64 = 90 * 24 * 60 * 60 * 1000;
pub(crate) const MAX_URL_BYTES: usize = 2048;
pub(crate) const MAX_TITLE_CHARS: usize = 256;
pub const MAX_PAGE: u32 = 100;
pub const MAX_HIGHLIGHTS: u32 = 12;
pub const MAX_SEARCH_CHARS: usize = 256;
pub const MAX_REMOVE: usize = 100;
const MAX_FAVICONS: i64 = 256;
const MAX_FAVICON_STORE_BYTES: i64 = 4 * 1024 * 1024;
const MAX_FAVICON_ORIGIN_BYTES: usize = 512;
const MAX_FAVICON_PNG_BYTES: usize = 32 * 1024;
const SCHEMA_VERSION: i64 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Visit {
    pub id: i64,
    pub url: String,
    pub title: Option<String>,
    pub visited_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cursor {
    pub visited_at: i64,
    pub id: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VisitPage {
    pub visits: Vec<Visit>,
    pub next: Option<Cursor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrequentSite {
    pub url: String,
    pub title: Option<String>,
    pub visit_count: i64,
    pub last_visited_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryHighlights {
    pub frequent: Vec<FrequentSite>,
    pub recent: Vec<Visit>,
}

pub(crate) fn open(path: &str) -> rusqlite::Result<Connection> {
    let mut connection = Connection::open(path)?;
    connection.pragma_update(None, "journal_mode", "WAL")?;
    connection.pragma_update(None, "synchronous", "NORMAL")?;
    connection.pragma_update(None, "busy_timeout", 5_000)?;
    migrate(&mut connection)?;
    Ok(connection)
}

fn migrate(connection: &mut Connection) -> rusqlite::Result<()> {
    let transaction = connection.transaction()?;
    let version: i64 = transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version >= SCHEMA_VERSION {
        return Ok(());
    }
    if version < 1 {
        let legacy = transaction.query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'browser_visits'",
            [],
            |row| row.get::<_, i64>(0),
        )? > 0;
        if legacy {
            transaction.execute_batch("ALTER TABLE browser_visits RENAME TO browser_visits_v0;")?;
        }
        transaction.execute_batch(
            "CREATE TABLE browser_visits (
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               url TEXT NOT NULL CHECK (length(url) BETWEEN 1 AND 2048),
               title TEXT CHECK (title IS NULL OR length(title) BETWEEN 1 AND 256),
               visited_at INTEGER NOT NULL CHECK (visited_at >= 0)
             ) STRICT;",
        )?;
        if legacy {
            transaction.execute_batch(
                "INSERT INTO browser_visits (id, url, title, visited_at)
                   SELECT id, url, title, visited_at FROM browser_visits_v0;
                 DROP TABLE browser_visits_v0;",
            )?;
        }
        transaction
            .execute_batch("CREATE INDEX browser_visits_by_time ON browser_visits(visited_at);")?;
    }
    if version < 2 {
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS origin_favicons (
               origin TEXT PRIMARY KEY CHECK (length(origin) BETWEEN 1 AND 512),
               png BLOB NOT NULL CHECK (length(png) BETWEEN 45 AND 32768),
               updated_at INTEGER NOT NULL CHECK (updated_at >= 0)
             ) STRICT;
             CREATE INDEX IF NOT EXISTS origin_favicons_by_time ON origin_favicons(updated_at);",
        )?;
    }
    transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    transaction.commit()
}

pub(crate) fn admissible(url: &str, visited_at: i64) -> bool {
    !url.is_empty() && url.len() <= MAX_URL_BYTES && visited_at >= 0
}

fn bounded_title(title: &str) -> Option<String> {
    let title = title.chars().take(MAX_TITLE_CHARS).collect::<String>();
    (!title.is_empty()).then_some(title)
}

pub(crate) fn insert(
    transaction: &Transaction<'_>,
    url: &str,
    title: Option<&str>,
    visited_at: i64,
) -> rusqlite::Result<i64> {
    transaction
        .prepare_cached("INSERT INTO browser_visits(url, title, visited_at) VALUES (?1, ?2, ?3)")?
        .execute(params![url, title.and_then(bounded_title), visited_at])?;
    Ok(transaction.last_insert_rowid())
}

pub(crate) fn replace_url(
    transaction: &Transaction<'_>,
    id: i64,
    url: &str,
    title: Option<&str>,
) -> rusqlite::Result<bool> {
    let changed = transaction
        .prepare_cached(
            "UPDATE browser_visits SET url = ?2, title = coalesce(?3, title) WHERE id = ?1",
        )?
        .execute(params![id, url, title.and_then(bounded_title)])?;
    Ok(changed == 1)
}

pub(crate) fn set_title(
    transaction: &Transaction<'_>,
    id: i64,
    title: &str,
) -> rusqlite::Result<()> {
    transaction
        .prepare_cached("UPDATE browser_visits SET title = ?2 WHERE id = ?1")?
        .execute(params![id, bounded_title(title)])?;
    Ok(())
}

pub(crate) fn prune(transaction: &Transaction<'_>, now: i64) -> rusqlite::Result<()> {
    transaction
        .prepare_cached("DELETE FROM browser_visits WHERE visited_at < ?1")?
        .execute(params![now.saturating_sub(RETENTION_MS)])?;
    let oldest_kept = transaction
        .prepare_cached(
            "SELECT visited_at, id FROM browser_visits
             ORDER BY visited_at DESC, id DESC LIMIT 1 OFFSET ?1",
        )?
        .query_row(params![MAX_VISITS - 1], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })
        .optional()?;
    if let Some((visited_at, id)) = oldest_kept {
        transaction
            .prepare_cached(
                "DELETE FROM browser_visits
                 WHERE visited_at < ?1 OR (visited_at = ?1 AND id < ?2)",
            )?
            .execute(params![visited_at, id])?;
    }
    Ok(())
}

pub(crate) fn page(
    connection: &Connection,
    search: &str,
    before: Option<Cursor>,
    limit: u32,
) -> rusqlite::Result<VisitPage> {
    let limit = limit.clamp(1, MAX_PAGE);
    let pattern = format!("%{}%", escape_like(search));
    let (visited_at, id) = before.map_or((i64::MAX, i64::MAX), |cursor| {
        (cursor.visited_at, cursor.id)
    });
    let mut statement = connection.prepare_cached(
        "SELECT id, url, title, visited_at FROM browser_visits
         WHERE (visited_at < ?1 OR (visited_at = ?1 AND id < ?2))
           AND (?3 = '%%' OR url LIKE ?3 ESCAPE '\\' OR title LIKE ?3 ESCAPE '\\')
         ORDER BY visited_at DESC, id DESC
         LIMIT ?4",
    )?;
    let mut visits = statement
        .query_map(params![visited_at, id, pattern, limit + 1], |row| {
            Ok(Visit {
                id: row.get(0)?,
                url: row.get(1)?,
                title: row.get(2)?,
                visited_at: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let next = if visits.len() > limit as usize {
        visits.truncate(limit as usize);
        visits.last().map(|visit| Cursor {
            visited_at: visit.visited_at,
            id: visit.id,
        })
    } else {
        None
    };
    Ok(VisitPage { visits, next })
}

pub(crate) fn highlights(
    connection: &Connection,
    frequent_limit: u32,
    recent_limit: u32,
) -> rusqlite::Result<HistoryHighlights> {
    let frequent_limit = frequent_limit.clamp(1, MAX_HIGHLIGHTS);
    let recent_limit = recent_limit.clamp(1, MAX_HIGHLIGHTS);
    let mut frequent_stmt = connection.prepare_cached(
        "SELECT v.url,
                (SELECT t.title FROM browser_visits t
                 WHERE t.url = v.url AND t.title IS NOT NULL
                 ORDER BY t.visited_at DESC, t.id DESC
                 LIMIT 1) AS latest_title,
                COUNT(*) AS visit_count,
                MAX(v.visited_at) AS last_visited_at
         FROM browser_visits v
         GROUP BY v.url
         ORDER BY visit_count DESC, last_visited_at DESC
         LIMIT ?1",
    )?;
    let frequent = frequent_stmt
        .query_map(params![frequent_limit], |row| {
            Ok(FrequentSite {
                url: row.get(0)?,
                title: row.get(1)?,
                visit_count: row.get(2)?,
                last_visited_at: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut recent_stmt = connection.prepare_cached(
        "SELECT id, url, title, visited_at
         FROM (
             SELECT id, url, title, visited_at,
                    ROW_NUMBER() OVER (PARTITION BY url ORDER BY visited_at DESC, id DESC) AS rn
             FROM browser_visits
         )
         WHERE rn = 1
         ORDER BY visited_at DESC, id DESC
         LIMIT ?1",
    )?;
    let recent = recent_stmt
        .query_map(params![recent_limit], |row| {
            Ok(Visit {
                id: row.get(0)?,
                url: row.get(1)?,
                title: row.get(2)?,
                visited_at: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    Ok(HistoryHighlights { frequent, recent })
}

pub(crate) fn remove(connection: &Connection, ids: &[i64]) -> rusqlite::Result<usize> {
    if ids.is_empty() {
        return Ok(0);
    }
    let placeholders = vec!["?"; ids.len()].join(",");
    let removed = connection.execute(
        &format!("DELETE FROM browser_visits WHERE id IN ({placeholders})"),
        params_from_iter(ids),
    )?;
    if removed > 0 {
        let _ = prune_orphaned_favicons(connection);
    }
    Ok(removed)
}

pub(crate) fn upsert_favicon(
    transaction: &Transaction<'_>,
    origin: &str,
    png: &[u8],
    updated_at: i64,
) -> rusqlite::Result<()> {
    if origin.is_empty()
        || origin.len() > MAX_FAVICON_ORIGIN_BYTES
        || png.len() < 45
        || png.len() > MAX_FAVICON_PNG_BYTES
        || updated_at < 0
    {
        return Ok(());
    }
    transaction.execute(
        "INSERT INTO origin_favicons (origin, png, updated_at)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(origin) DO UPDATE SET png = excluded.png, updated_at = excluded.updated_at",
        params![origin, png, updated_at],
    )?;
    transaction.execute(
        "DELETE FROM origin_favicons
         WHERE origin IN (
           SELECT origin FROM origin_favicons
           ORDER BY updated_at DESC, origin ASC
           LIMIT -1 OFFSET ?1
         )",
        params![MAX_FAVICONS],
    )?;
    while transaction.query_row(
        "SELECT COALESCE(SUM(length(png)), 0) FROM origin_favicons",
        [],
        |r| r.get::<_, i64>(0),
    )? > MAX_FAVICON_STORE_BYTES
    {
        let deleted = transaction.execute(
            "DELETE FROM origin_favicons
             WHERE origin IN (SELECT origin FROM origin_favicons ORDER BY updated_at ASC LIMIT 1)",
            [],
        )?;
        if deleted == 0 {
            break;
        }
    }
    Ok(())
}

pub(crate) fn list_favicons(connection: &Connection) -> rusqlite::Result<Vec<(String, Vec<u8>)>> {
    let mut stmt = connection
        .prepare("SELECT origin, png FROM origin_favicons ORDER BY updated_at DESC LIMIT ?1")?;
    let rows = stmt
        .query_map(params![MAX_FAVICONS], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub(crate) fn remove_favicon(connection: &Connection, origin: &str) -> rusqlite::Result<usize> {
    connection.execute(
        "DELETE FROM origin_favicons WHERE origin = ?1",
        params![origin],
    )
}

fn prune_orphaned_favicons(connection: &Connection) -> rusqlite::Result<usize> {
    connection.execute(
        "DELETE FROM origin_favicons
         WHERE NOT EXISTS (
           SELECT 1 FROM browser_visits v
           WHERE substr(v.url, 1, length(origin_favicons.origin)) = origin_favicons.origin
             AND (
               length(v.url) = length(origin_favicons.origin)
               OR substr(v.url, length(origin_favicons.origin) + 1, 1) IN ('/', '?', '#')
             )
         )",
        [],
    )
}

pub(crate) fn remove_range(connection: &Connection, from: i64, to: i64) -> rusqlite::Result<usize> {
    let all = from == i64::MIN && to == i64::MAX;
    if all {
        let _ = connection.execute("DELETE FROM origin_favicons", []);
    }
    let removed = connection.execute(
        "DELETE FROM browser_visits WHERE visited_at >= ?1 AND visited_at < ?2",
        params![from, to],
    )?;
    if !all && removed > 0 {
        let _ = prune_orphaned_favicons(connection);
    }
    Ok(removed)
}

fn escape_like(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        if matches!(character, '%' | '_' | '\\') {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}
