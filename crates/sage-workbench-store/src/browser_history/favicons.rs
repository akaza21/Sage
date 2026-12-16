//! Bounded SQLite storage and origin-scoped orphan pruning for `origin_favicons` (`P3-13`).

use std::collections::BTreeSet;

use rusqlite::{Connection, Transaction, params};

const MAX_FAVICONS: i64 = 256;
const MAX_FAVICON_STORE_BYTES: i64 = 4 * 1024 * 1024;
const MAX_FAVICON_ORIGIN_BYTES: usize = 512;
const MAX_FAVICON_PNG_BYTES: usize = 32 * 1024;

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

fn url_origin(url: &str) -> Option<String> {
    let scheme_end = url.find("://")?;
    let rest = &url[scheme_end + 3..];
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    (host_end > 0).then(|| url[..scheme_end + 3 + host_end].to_owned())
}

pub(crate) fn collect_origins<P: rusqlite::Params>(
    connection: &Connection,
    sql: &str,
    params: P,
) -> rusqlite::Result<Vec<String>> {
    let mut stmt = connection.prepare(sql)?;
    let mut origins = BTreeSet::new();
    let mut rows = stmt.query(params)?;
    while let Some(row) = rows.next()? {
        if let Ok(url) = row.get::<_, String>(0)
            && let Some(origin) = url_origin(&url)
        {
            origins.insert(origin);
        }
    }
    Ok(origins.into_iter().collect())
}

pub(crate) fn prune_orphaned_for_origins(
    connection: &Connection,
    origins: &[String],
) -> rusqlite::Result<usize> {
    let mut pruned = 0usize;
    let mut check = connection.prepare_cached(
        "SELECT EXISTS(
           SELECT 1 FROM browser_visits
           WHERE url = ?1
              OR (url >= ?2 AND url < ?3)
              OR (url >= ?4 AND url < ?5)
              OR (url >= ?6 AND url < ?7)
         )",
    )?;
    for origin in origins {
        let still_visited: bool = check.query_row(
            params![
                origin,
                format!("{origin}/"),
                format!("{origin}0"),
                format!("{origin}?"),
                format!("{origin}@"),
                format!("{origin}#"),
                format!("{origin}$"),
            ],
            |r| r.get(0),
        )?;
        if !still_visited {
            pruned += remove_favicon(connection, origin)?;
        }
    }
    Ok(pruned)
}
