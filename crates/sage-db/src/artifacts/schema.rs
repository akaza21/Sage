use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use rusqlite::Connection;
use sage_core::artifacts::{ArtifactKind, MAX_SEGMENT_BYTES};
use sage_core::error::{AppError, AppResult};
use sage_core::files::{open_read_no_follow, reject_path_alias};

use crate::columns::{add_column, has_column};
use crate::error::SqliteResultExt;
use crate::query::Query;

use super::types::{validate_artifact_id, validate_path_segment};

pub(super) const ARTIFACTS_SCHEMA_VERSION: i32 = 3;

pub(super) struct MirrorWriteOutcome {
    pub path: PathBuf,
    pub wrote: bool,
}

pub(super) const SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS chat_artifacts (
    id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    chat_id TEXT NOT NULL,
    turn_id TEXT,
    title TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('markdown', 'mermaid', 'svg', 'html', 'csv', 'code', 'image', 'audio', 'video', 'widget', 'diagram')),
    language TEXT,
    summary TEXT NOT NULL,
    actionable INTEGER NOT NULL DEFAULT 0 CHECK(actionable IN (0, 1)),
    version INTEGER NOT NULL DEFAULT 1 CHECK(version >= 1 AND version <= 200),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    content_sha256 TEXT,
    PRIMARY KEY (project_id, chat_id, id)
) STRICT;

CREATE INDEX IF NOT EXISTS idx_chat_artifacts_chat_updated
    ON chat_artifacts (project_id, chat_id, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_chat_artifacts_cursor
    ON chat_artifacts (project_id, chat_id, updated_at DESC, id ASC);

CREATE TABLE IF NOT EXISTS artifact_payloads (
    id INTEGER PRIMARY KEY,
    sha256 TEXT NOT NULL,
    byte_len INTEGER NOT NULL CHECK(byte_len >= 0),
    content TEXT NOT NULL
) STRICT;

CREATE INDEX IF NOT EXISTS idx_artifact_payloads_sha
    ON artifact_payloads (sha256, byte_len);

CREATE TABLE IF NOT EXISTS artifact_versions (
    project_id TEXT NOT NULL,
    chat_id TEXT NOT NULL,
    artifact_id TEXT NOT NULL,
    version INTEGER NOT NULL CHECK(version >= 1 AND version <= 200),
    title TEXT NOT NULL,
    summary TEXT NOT NULL,
    content TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    payload_id INTEGER REFERENCES artifact_payloads (id),
    PRIMARY KEY (project_id, chat_id, artifact_id, version),
    FOREIGN KEY (project_id, chat_id, artifact_id)
        REFERENCES chat_artifacts (project_id, chat_id, id)
        ON DELETE CASCADE
) STRICT;

CREATE TABLE IF NOT EXISTS artifact_annotations (
    id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    chat_id TEXT NOT NULL,
    artifact_id TEXT NOT NULL,
    version INTEGER NOT NULL CHECK(version >= 1 AND version <= 200),
    quote TEXT NOT NULL,
    anchor TEXT NOT NULL,
    anchor_kind TEXT NOT NULL DEFAULT 'text' CHECK(anchor_kind IN ('text', 'line', 'node', 'pin', 'rect', 'widget')),
    anchor_json TEXT,
    comment TEXT NOT NULL,
    resolved INTEGER NOT NULL DEFAULT 0 CHECK(resolved IN (0, 1)),
    created_at INTEGER NOT NULL,
    resolved_at INTEGER,
    PRIMARY KEY (project_id, chat_id, artifact_id, id),
    FOREIGN KEY (project_id, chat_id, artifact_id)
        REFERENCES chat_artifacts (project_id, chat_id, id)
        ON DELETE CASCADE
) STRICT;

CREATE INDEX IF NOT EXISTS idx_artifact_annotations_unresolved
    ON artifact_annotations (project_id, chat_id, artifact_id, resolved, created_at);
";

pub(super) fn configure_connection(connection: &Connection) -> AppResult<()> {
    connection.script(
        "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA foreign_keys = ON;
             PRAGMA cache_size = -512;
             PRAGMA wal_autocheckpoint = 256;
             PRAGMA journal_size_limit = 8388608;",
    )?;
    let user_version: i32 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .db()?;
    if user_version > ARTIFACTS_SCHEMA_VERSION {
        return Err(AppError::Unsupported(format!(
            "artifacts.db schema version {user_version} is newer than supported version {ARTIFACTS_SCHEMA_VERSION}"
        )));
    }
    let has_core_table = connection
        .maybe(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='chat_artifacts'",
            [],
            |row| row.get::<_, i64>(0),
        )?
        .is_some();
    if user_version == ARTIFACTS_SCHEMA_VERSION && has_core_table {
        return Ok(());
    }
    connection.script(SCHEMA_SQL)?;
    upgrade_schema_if_needed(connection)?;
    connection.script(
        "CREATE INDEX IF NOT EXISTS idx_artifact_versions_payload
             ON artifact_versions (payload_id);",
    )?;
    connection
        .pragma_update(None, "user_version", ARTIFACTS_SCHEMA_VERSION)
        .db()?;
    Ok(())
}

/// Upgrades legacy artifact databases whose `chat_artifacts` table has the old
/// `version <= 20` cap, old kind `CHECK` constraint, or lacks v2 columns/indexes.
fn upgrade_schema_if_needed(connection: &Connection) -> AppResult<()> {
    let table_sql: String = connection.one(
        "SELECT sql FROM sqlite_master WHERE type='table' AND name='chat_artifacts'",
        [],
        |row| row.get(0),
    )?;
    let annotations_sql: String = connection.one(
        "SELECT sql FROM sqlite_master WHERE type='table' AND name='artifact_annotations'",
        [],
        |row| row.get(0),
    )?;
    let has_language = has_column(connection, "chat_artifacts", "language")?;
    let has_content_sha = has_column(connection, "chat_artifacts", "content_sha256")?;
    let has_payload_id = has_column(connection, "artifact_versions", "payload_id")?;
    let has_anchor_kind = has_column(connection, "artifact_annotations", "anchor_kind")?;
    let has_anchor_json = has_column(connection, "artifact_annotations", "anchor_json")?;
    let needs_rebuild = table_sql.contains("version <= 20)")
        || !table_sql.contains("'mermaid'")
        || !table_sql.contains("'widget'")
        || !annotations_sql.contains("'widget'");
    if !needs_rebuild {
        add_column(connection, "chat_artifacts", "language", "TEXT")?;
        add_column(connection, "chat_artifacts", "content_sha256", "TEXT")?;
        add_column(
            connection,
            "artifact_versions",
            "payload_id",
            "INTEGER REFERENCES artifact_payloads (id)",
        )?;
        add_column(
            connection,
            "artifact_annotations",
            "anchor_kind",
            "TEXT NOT NULL DEFAULT 'text'",
        )?;
        add_column(connection, "artifact_annotations", "anchor_json", "TEXT")?;
        connection.script(
            "CREATE INDEX IF NOT EXISTS idx_chat_artifacts_cursor
                 ON chat_artifacts (project_id, chat_id, updated_at DESC, id ASC);
             CREATE INDEX IF NOT EXISTS idx_artifact_versions_payload
                 ON artifact_versions (payload_id);",
        )?;
        return Ok(());
    }
    let language_expr = if has_language { "language" } else { "NULL" };
    let content_sha_expr = if has_content_sha {
        "content_sha256"
    } else {
        "NULL"
    };
    let payload_id_expr = if has_payload_id { "payload_id" } else { "NULL" };
    let anchor_kind_expr = if has_anchor_kind {
        "anchor_kind"
    } else {
        "'text'"
    };
    let anchor_json_expr = if has_anchor_json {
        "anchor_json"
    } else {
        "NULL"
    };
    let copy_sql = format!(
        "INSERT INTO chat_artifacts
             (id, project_id, chat_id, turn_id, title, kind, language, summary, actionable, version, created_at, updated_at, content_sha256)
         SELECT id, project_id, chat_id, turn_id, title,
                CASE WHEN kind = 'diagram' THEN 'mermaid' ELSE kind END,
                {language_expr}, summary, actionable, version, created_at, updated_at, {content_sha_expr}
         FROM chat_artifacts_old;
         INSERT INTO artifact_versions
             (project_id, chat_id, artifact_id, version, title, summary, content, created_at, payload_id)
         SELECT project_id, chat_id, artifact_id, version, title, summary, content, created_at, {payload_id_expr}
         FROM artifact_versions_old;
         INSERT INTO artifact_annotations
             (id, project_id, chat_id, artifact_id, version, quote, anchor, anchor_kind, anchor_json, comment, resolved, created_at, resolved_at)
         SELECT id, project_id, chat_id, artifact_id, version, quote, anchor, {anchor_kind_expr}, {anchor_json_expr}, comment, resolved, created_at, resolved_at
         FROM artifact_annotations_old;
         DROP TABLE artifact_annotations_old;
         DROP TABLE artifact_versions_old;
         DROP TABLE chat_artifacts_old;
         COMMIT;"
    );
    connection.script("PRAGMA foreign_keys = OFF;")?;
    let step = (|| -> rusqlite::Result<()> {
        connection.execute_batch(
            "BEGIN IMMEDIATE;
             ALTER TABLE chat_artifacts RENAME TO chat_artifacts_old;
             ALTER TABLE artifact_versions RENAME TO artifact_versions_old;
             ALTER TABLE artifact_annotations RENAME TO artifact_annotations_old;
             DROP INDEX IF EXISTS idx_chat_artifacts_chat_updated;
             DROP INDEX IF EXISTS idx_chat_artifacts_cursor;
             DROP INDEX IF EXISTS idx_artifact_versions_payload;
             DROP INDEX IF EXISTS idx_artifact_annotations_unresolved;",
        )?;
        connection.execute_batch(SCHEMA_SQL)?;
        connection.execute_batch(&copy_sql)
    })();
    if let Err(err) = step {
        let _ = connection.execute_batch("ROLLBACK; PRAGMA foreign_keys = ON;");
        return Err(err).db();
    }
    connection.script("PRAGMA foreign_keys = ON;")
}

pub(super) fn reject_sidecar_aliases(database_path: &Path) -> AppResult<()> {
    reject_path_alias(database_path)?;
    if let Some(base) = database_path.to_str() {
        for suffix in ["-wal", "-shm", "-journal"] {
            reject_path_alias(Path::new(&format!("{base}{suffix}")))?;
        }
    }
    Ok(())
}

pub(super) fn ensure_directory_no_alias(path: &Path) -> AppResult<()> {
    reject_path_alias(path)?;
    fs::create_dir_all(path)?;
    reject_path_alias(path)?;
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() {
        return Err(AppError::InvalidRequest(
            "artifact directory path is not a directory".into(),
        ));
    }
    Ok(())
}

pub(super) fn resolve_artifact_path(
    root: &Path,
    project_id: &str,
    chat_id: &str,
    id: &str,
    kind: ArtifactKind,
) -> AppResult<PathBuf> {
    validate_path_segment("project_id", project_id, MAX_SEGMENT_BYTES)?;
    validate_path_segment("chat_id", chat_id, MAX_SEGMENT_BYTES)?;
    validate_artifact_id(id)?;
    Ok(root
        .join(project_id)
        .join(chat_id)
        .join(format!("{id}.{}", kind.extension())))
}

/// Writes the artifact mirror file atomically, skipping the staging write and
/// `sync_all` when the existing non-alias regular file is already byte-identical.
pub(super) fn write_artifact_mirror(
    root: &Path,
    project_id: &str,
    chat_id: &str,
    id: &str,
    kind: ArtifactKind,
    content: &str,
) -> AppResult<MirrorWriteOutcome> {
    let target = resolve_artifact_path(root, project_id, chat_id, id, kind)?;
    ensure_directory_no_alias(root)?;
    let project_dir = root.join(project_id);
    ensure_directory_no_alias(&project_dir)?;
    let chat_dir = project_dir.join(chat_id);
    ensure_directory_no_alias(&chat_dir)?;
    reject_path_alias(&target)?;

    if mirror_matches_bytes(&target, content.as_bytes())? {
        return Ok(MirrorWriteOutcome {
            path: target,
            wrote: false,
        });
    }

    let staging = chat_dir.join(format!(".tmp.{id}.{}", kind.extension()));
    reject_path_alias(&staging)?;
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(&staging)?;
    file.write_all(content.as_bytes())?;
    file.sync_all()?;
    drop(file);
    reject_path_alias(&target)?;
    fs::rename(&staging, &target)?;
    Ok(MirrorWriteOutcome {
        path: target,
        wrote: true,
    })
}

fn mirror_matches_bytes(target: &Path, expected: &[u8]) -> AppResult<bool> {
    reject_path_alias(target)?;
    let meta = match fs::symlink_metadata(target) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err.into()),
    };
    if !meta.is_file() || meta.len() != expected.len() as u64 {
        return Ok(false);
    }
    let file = open_read_no_follow(target)?;
    let file_meta = file.metadata()?;
    if !file_meta.is_file() || file_meta.len() != expected.len() as u64 {
        return Ok(false);
    }
    let mut existing = Vec::with_capacity(expected.len());
    file.take(expected.len() as u64 + 1)
        .read_to_end(&mut existing)?;
    Ok(existing.as_slice() == expected)
}

pub(super) fn remove_chat_mirror_dir(
    root: &Path,
    project_id: &str,
    chat_id: &str,
) -> AppResult<()> {
    validate_path_segment("project_id", project_id, MAX_SEGMENT_BYTES)?;
    validate_path_segment("chat_id", chat_id, MAX_SEGMENT_BYTES)?;
    reject_path_alias(root)?;
    let project_dir = root.join(project_id);
    reject_path_alias(&project_dir)?;
    let chat_dir = project_dir.join(chat_id);
    reject_path_alias(&chat_dir)?;
    if chat_dir.exists() {
        fs::remove_dir_all(&chat_dir)?;
    }
    Ok(())
}

pub(super) fn move_chat_mirror_dir(
    root: &Path,
    source_project_id: &str,
    target_project_id: &str,
    chat_id: &str,
) -> AppResult<()> {
    validate_path_segment("project_id", source_project_id, MAX_SEGMENT_BYTES)?;
    validate_path_segment("project_id", target_project_id, MAX_SEGMENT_BYTES)?;
    validate_path_segment("chat_id", chat_id, MAX_SEGMENT_BYTES)?;
    if source_project_id == target_project_id {
        return Ok(());
    }
    reject_path_alias(root)?;
    let source_dir = root.join(source_project_id).join(chat_id);
    reject_path_alias(&root.join(source_project_id))?;
    reject_path_alias(&source_dir)?;
    if !source_dir.exists() {
        return Ok(());
    }
    let target_project = root.join(target_project_id);
    ensure_directory_no_alias(&target_project)?;
    let target_dir = target_project.join(chat_id);
    reject_path_alias(&target_dir)?;
    if !target_dir.exists() {
        fs::rename(&source_dir, &target_dir)?;
    }
    Ok(())
}
