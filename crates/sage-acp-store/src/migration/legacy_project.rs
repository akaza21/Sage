use std::path::{Component, Path, PathBuf};

use rusqlite::Connection;
use sage_core::{error::AppResult, win32_path::authority_path_key};
use sage_db::{error::SqliteResultExt, query::Query};
use sage_project::conservative_overlap_key;
use sage_workspace::validate_contract_path;

use super::{invalid, limit, limits::exists};
use crate::persisted_limits::{MAX_TOTAL_DIRTY_BYTES, MAX_TOTAL_DIRTY_METADATA_BYTES};

const PROJECT_BYTES: i64 = 2 * 1024 * 1024;
const ROOT_BYTES: i64 = 16 * 1024 * 1024;
const TAB_BYTES: i64 = 64 * 1024 * 1024;

pub(super) fn preflight(connection: &Connection) -> AppResult<()> {
    if exists(
        connection,
        "SELECT 1 FROM projects
         WHERE octet_length(id) NOT BETWEEN 1 AND 512
            OR octet_length(name) NOT BETWEEN 1 AND 1024
         UNION ALL
         SELECT 1 FROM project_roots
         WHERE octet_length(project_id) NOT BETWEEN 1 AND 512
            OR octet_length(absolute_path) NOT BETWEEN 1 AND 32768
         UNION ALL
         SELECT 1 FROM workbench_tabs
         WHERE octet_length(id) NOT BETWEEN 1 AND 512
            OR octet_length(project_id) NOT BETWEEN 1 AND 512
            OR octet_length(title) NOT BETWEEN 1 AND 1024
            OR octet_length(metadata_json) > 65536",
    )? {
        return limit("legacy project metadata violates scalar byte limits");
    }
    for (rows, maximum, message) in [
        (
            "SUM(octet_length(id) + octet_length(name)) FROM projects",
            PROJECT_BYTES,
            "legacy projects exceed their aggregate byte limit",
        ),
        (
            "SUM(octet_length(project_id) + octet_length(absolute_path)) FROM project_roots",
            ROOT_BYTES,
            "legacy roots exceed their aggregate byte limit",
        ),
        (
            "SUM(octet_length(id) + octet_length(project_id) + octet_length(kind)
               + octet_length(title) + COALESCE(octet_length(status), 0)
               + octet_length(metadata_json)) FROM workbench_tabs",
            TAB_BYTES,
            "legacy tabs exceed their aggregate byte limit",
        ),
    ] {
        let bytes: Option<i64> = connection.one(&format!("SELECT {rows}"), [], |row| row.get(0))?;
        if bytes > Some(maximum) {
            return limit(message);
        }
    }
    if connection.column_exists(None, "project_roots", "id").db()? {
        return validate_v4_ownership(connection);
    }
    if connection.table_exists(None, "editor_buffers").db()?
        && exists(
            connection,
            &format!(
                "SELECT 1 FROM editor_buffers GROUP BY project_id
                 HAVING SUM(octet_length(buffer_content)) > {MAX_TOTAL_DIRTY_BYTES}
                    OR SUM(octet_length(project_id) + octet_length(relative_path)
                         + octet_length(base_fingerprint) + octet_length(line_ending)
                         + octet_length(buffer_fingerprint)
                         + COALESCE(octet_length(pending_temp_path), 0))
                       > {MAX_TOTAL_DIRTY_METADATA_BYTES}"
            ),
        )?
    {
        return limit("legacy project exceeds dirty-buffer recovery limits");
    }
    Ok(())
}

fn validate_v4_ownership(connection: &Connection) -> AppResult<()> {
    if exists(
        connection,
        "SELECT 1 FROM project_roots r LEFT JOIN projects p ON p.id=r.project_id
         WHERE p.id IS NULL OR octet_length(r.id) NOT BETWEEN 1 AND 512
            OR octet_length(r.canonical_key)=0
         UNION ALL
         SELECT 1 FROM workbench_tabs t LEFT JOIN projects p ON p.id=t.project_id
         WHERE p.id IS NULL OR json_valid(t.metadata_json)=0
         UNION ALL
         SELECT 1 FROM editor_buffers b
         LEFT JOIN project_roots r ON r.id=b.root_id AND r.project_id=b.project_id
         WHERE r.id IS NULL OR b.buffer_byte_len <> octet_length(b.buffer_content)
         UNION ALL
         SELECT 1 FROM projects p
         WHERE NOT EXISTS(SELECT 1 FROM project_roots r WHERE r.project_id=p.id)",
    )? {
        return invalid("legacy project/resource ownership metadata is corrupt");
    }
    for (path, key) in connection.rows(
        "SELECT absolute_path, canonical_key FROM project_roots",
        [],
        |row| <(String, String)>::try_from(row),
    )? {
        let path = Path::new(&path);
        validate_root(path)?;
        // The persisted key is a folded duplicate index, not root authority.
        if conservative_overlap_key(Path::new(&key)) != conservative_overlap_key(path) {
            return invalid("legacy project root canonical identity is corrupt");
        }
    }
    let paths: Vec<String> =
        connection.rows("SELECT relative_path FROM editor_buffers", [], |row| {
            row.get(0)
        })?;
    paths
        .iter()
        .try_for_each(|path| validate_contract_path(path, false))
}

fn validate_root(path: &Path) -> AppResult<()> {
    if !path.is_absolute() {
        return invalid("legacy project root is not absolute");
    }
    match path.canonicalize() {
        Ok(canonical) if authority_path_key(&canonical) != authority_path_key(path) => {
            invalid("legacy project root spelling is not canonical")
        }
        Err(_)
            if path
                .components()
                .any(|part| matches!(part, Component::CurDir | Component::ParentDir))
                || path.components().collect::<PathBuf>() != path =>
        {
            invalid("missing legacy project root is not normalized")
        }
        _ => Ok(()),
    }
}
