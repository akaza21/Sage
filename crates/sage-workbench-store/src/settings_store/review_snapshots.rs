//! Persistent SQLite `"Changes since your last review"` (`Mark reviewed`) checkpoints.

use std::collections::HashMap;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use sage_domain::resource::ResourceRef;

use super::SettingsStore;
pub use super::review_authorship::{
    ChangeAuthorship, ChangeSinceLastReview, CurrentReviewFileState, MarkReviewedResult,
    ReviewCheckpoint, ReviewSnapshotFile, ReviewSnapshotFileInput, TurnFileEditPair,
    compute_changes_since_last_review, content_sha256_hex,
};

/// Worst-case total excerpt footprint in `settings.db`: 32 x 512 KiB = 16 MiB.
pub const MAX_REVIEW_CHECKPOINTS: usize = 32;
pub const MAX_REVIEW_SNAPSHOT_FILES: usize = 300;
pub const MAX_REVIEW_SNAPSHOT_FILE_BYTES: usize = 32 * 1024;
pub const MAX_REVIEW_SNAPSHOT_TOTAL_BYTES: usize = 512 * 1024;
const MAX_ID_BYTES: usize = 512;
const MAX_HASH_BYTES: usize = 128;

fn ensure_schema(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS review_checkpoints (
               project_id TEXT NOT NULL,
               chat_id TEXT NOT NULL,
               checkpoint_seq INTEGER NOT NULL CHECK (checkpoint_seq >= 1),
               last_turn_id TEXT,
               marked_at_ms INTEGER NOT NULL,
               files_truncated INTEGER NOT NULL DEFAULT 0 CHECK (files_truncated IN (0, 1)),
               PRIMARY KEY (project_id, chat_id)
             ) STRICT;
             CREATE TABLE IF NOT EXISTS review_checkpoint_files (
               project_id TEXT NOT NULL,
               chat_id TEXT NOT NULL,
               root_id TEXT NOT NULL,
               relative_path TEXT NOT NULL,
               content_sha256 TEXT,
               excerpt TEXT,
               deleted INTEGER NOT NULL DEFAULT 0 CHECK (deleted IN (0, 1)),
               excerpt_truncated INTEGER NOT NULL DEFAULT 0 CHECK (excerpt_truncated IN (0, 1)),
               sort_order INTEGER NOT NULL DEFAULT 0,
               PRIMARY KEY (project_id, chat_id, root_id, relative_path)
             ) STRICT;
             CREATE INDEX IF NOT EXISTS idx_review_checkpoints_marked_at
               ON review_checkpoints (marked_at_ms, project_id, chat_id);",
        )
        .db()
}

fn checkpoints_table_exists(connection: &Connection) -> AppResult<bool> {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'review_checkpoints')",
            [],
            |row| row.get(0),
        )
        .db()
}

impl SettingsStore {
    pub fn mark_chat_reviewed(
        &self,
        project_id: &str,
        chat_id: &str,
        last_turn_id: Option<&str>,
        marked_at_ms: i64,
        files: &[ReviewSnapshotFileInput],
    ) -> AppResult<MarkReviewedResult> {
        let project_id = validate_id("project_id", project_id)?;
        let chat_id = validate_id("chat_id", chat_id)?;
        let last_turn_id = last_turn_id
            .map(|t| validate_id("last_turn_id", t))
            .transpose()?;
        let (normalized, files_truncated) = normalize_files(files)?;

        let mut conn = self.0.lock().expect("settings lock");
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .db()?;
        ensure_schema(&tx)?;
        let existing = load_checkpoint_in_conn(&tx, &project_id, &chat_id)?;
        if let Some(prev) = existing.as_ref()
            && prev.last_turn_id == last_turn_id
            && prev.files_truncated == files_truncated
            && prev.files == normalized
        {
            // Touch `marked_at_ms` on idempotent re-mark so a recently re-reviewed chat is not
            // evicted ahead of stale chats, without bumping `checkpoint_seq` or rewriting files.
            let touched_ms = prev.marked_at_ms.max(marked_at_ms);
            if touched_ms != prev.marked_at_ms {
                tx.execute(
                    "UPDATE review_checkpoints SET marked_at_ms = ?1
                     WHERE project_id = ?2 AND chat_id = ?3",
                    params![touched_ms, project_id, chat_id],
                )
                .db()?;
            }
            tx.commit().db()?;
            let mut checkpoint = prev.clone();
            checkpoint.marked_at_ms = touched_ms;
            return Ok(MarkReviewedResult {
                checkpoint,
                changed: false,
            });
        }

        let next_seq = existing.as_ref().map_or(1, |c| c.checkpoint_seq + 1);
        if existing.is_none() {
            evict_excess_checkpoints(&tx)?;
        }
        tx.execute(
            "INSERT INTO review_checkpoints
               (project_id, chat_id, checkpoint_seq, last_turn_id, marked_at_ms, files_truncated)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(project_id, chat_id) DO UPDATE SET
               checkpoint_seq = excluded.checkpoint_seq,
               last_turn_id = excluded.last_turn_id,
               marked_at_ms = excluded.marked_at_ms,
               files_truncated = excluded.files_truncated",
            params![
                project_id,
                chat_id,
                next_seq as i64,
                last_turn_id,
                marked_at_ms,
                i64::from(files_truncated),
            ],
        )
        .db()?;
        tx.execute(
            "DELETE FROM review_checkpoint_files WHERE project_id = ?1 AND chat_id = ?2",
            params![project_id, chat_id],
        )
        .db()?;
        for (idx, file) in normalized.iter().enumerate() {
            tx.execute(
                "INSERT INTO review_checkpoint_files
                   (project_id, chat_id, root_id, relative_path, content_sha256, excerpt, deleted, excerpt_truncated, sort_order)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    project_id,
                    chat_id,
                    file.resource.root_id,
                    file.resource.relative_path,
                    file.content_sha256,
                    file.excerpt,
                    i64::from(file.deleted),
                    i64::from(file.excerpt_truncated),
                    idx as i64,
                ],
            )
            .db()?;
        }
        tx.commit().db()?;
        Ok(MarkReviewedResult {
            checkpoint: ReviewCheckpoint {
                project_id,
                chat_id,
                checkpoint_seq: next_seq,
                last_turn_id,
                marked_at_ms,
                files: normalized,
                files_truncated,
            },
            changed: true,
        })
    }

    pub fn load_review_checkpoint(
        &self,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<Option<ReviewCheckpoint>> {
        let project_id = validate_id("project_id", project_id)?;
        let chat_id = validate_id("chat_id", chat_id)?;
        let conn = self.0.lock().expect("settings lock");
        if !checkpoints_table_exists(&conn)? {
            return Ok(None);
        }
        load_checkpoint_in_conn(&conn, &project_id, &chat_id)
    }

    pub fn clear_review_checkpoint(&self, project_id: &str, chat_id: &str) -> AppResult<bool> {
        let project_id = validate_id("project_id", project_id)?;
        let chat_id = validate_id("chat_id", chat_id)?;
        let mut conn = self.0.lock().expect("settings lock");
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .db()?;
        if !checkpoints_table_exists(&tx)? {
            tx.commit().db()?;
            return Ok(false);
        }
        tx.execute(
            "DELETE FROM review_checkpoint_files WHERE project_id = ?1 AND chat_id = ?2",
            params![project_id, chat_id],
        )
        .db()?;
        let removed = tx
            .execute(
                "DELETE FROM review_checkpoints WHERE project_id = ?1 AND chat_id = ?2",
                params![project_id, chat_id],
            )
            .db()?;
        tx.commit().db()?;
        Ok(removed > 0)
    }

    pub fn backup_database_to(&self, destination: &Path) -> AppResult<()> {
        let target = destination.to_str().ok_or_else(|| {
            AppError::InvalidRequest("backup destination path must be valid UTF-8".into())
        })?;
        if target.trim().is_empty() || destination.exists() {
            return Err(AppError::InvalidRequest(
                "backup destination must be a non-empty new file path".into(),
            ));
        }
        let conn = self.0.lock().expect("settings lock");
        conn.execute("VACUUM INTO ?1", [target]).db()?;
        Ok(())
    }
}

fn load_checkpoint_in_conn(
    conn: &Connection,
    project_id: &str,
    chat_id: &str,
) -> AppResult<Option<ReviewCheckpoint>> {
    let header = conn
        .query_row(
            "SELECT checkpoint_seq, last_turn_id, marked_at_ms, files_truncated
             FROM review_checkpoints WHERE project_id = ?1 AND chat_id = ?2",
            params![project_id, chat_id],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)? != 0,
                ))
            },
        )
        .optional()
        .db()?;
    let Some((seq, last_turn_id, marked_at_ms, files_truncated)) = header else {
        return Ok(None);
    };
    let mut stmt = conn
        .prepare(
            "SELECT root_id, relative_path, content_sha256, excerpt, deleted, excerpt_truncated
             FROM review_checkpoint_files
             WHERE project_id = ?1 AND chat_id = ?2
             ORDER BY sort_order ASC, root_id ASC, relative_path ASC
             LIMIT ?3",
        )
        .db()?;
    let files = stmt
        .query_map(
            params![project_id, chat_id, MAX_REVIEW_SNAPSHOT_FILES as i64],
            |row| {
                Ok(ReviewSnapshotFile {
                    resource: ResourceRef {
                        root_id: row.get(0)?,
                        relative_path: row.get(1)?,
                    },
                    content_sha256: row.get(2)?,
                    excerpt: row.get(3)?,
                    deleted: row.get::<_, i64>(4)? != 0,
                    excerpt_truncated: row.get::<_, i64>(5)? != 0,
                })
            },
        )
        .db()?
        .collect::<Result<Vec<_>, _>>()
        .db()?;
    Ok(Some(ReviewCheckpoint {
        project_id: project_id.to_owned(),
        chat_id: chat_id.to_owned(),
        checkpoint_seq: u64::try_from(seq).unwrap_or(1),
        last_turn_id,
        marked_at_ms,
        files,
        files_truncated,
    }))
}

fn evict_excess_checkpoints(tx: &Transaction<'_>) -> AppResult<()> {
    let count: i64 = tx
        .query_row("SELECT COUNT(*) FROM review_checkpoints", [], |row| {
            row.get(0)
        })
        .db()?;
    let limit = MAX_REVIEW_CHECKPOINTS as i64;
    if count < limit {
        return Ok(());
    }
    let to_drop = (count - limit + 1).max(1);
    let mut stmt = tx
        .prepare(
            "SELECT project_id, chat_id FROM review_checkpoints
             ORDER BY marked_at_ms ASC, project_id ASC, chat_id ASC
             LIMIT ?1",
        )
        .db()?;
    let victims = stmt
        .query_map([to_drop], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .db()?
        .collect::<Result<Vec<_>, _>>()
        .db()?;
    drop(stmt);
    for (pid, cid) in victims {
        tx.execute(
            "DELETE FROM review_checkpoint_files WHERE project_id = ?1 AND chat_id = ?2",
            params![pid, cid],
        )
        .db()?;
        tx.execute(
            "DELETE FROM review_checkpoints WHERE project_id = ?1 AND chat_id = ?2",
            params![pid, cid],
        )
        .db()?;
    }
    Ok(())
}

fn normalize_files(
    files: &[ReviewSnapshotFileInput],
) -> AppResult<(Vec<ReviewSnapshotFile>, bool)> {
    let mut index_by_key: HashMap<(String, String), usize> = HashMap::new();
    let mut deduped: Vec<&ReviewSnapshotFileInput> = Vec::new();
    let mut truncated = false;
    for input in files {
        let root_id = validate_id("root_id", &input.resource.root_id)?;
        let rel = validate_relative_path(&input.resource.relative_path)?;
        let key = (root_id, rel);
        if let Some(&idx) = index_by_key.get(&key) {
            deduped[idx] = input;
        } else if deduped.len() >= MAX_REVIEW_SNAPSHOT_FILES {
            truncated = true;
        } else {
            index_by_key.insert(key, deduped.len());
            deduped.push(input);
        }
    }
    let mut remaining_bytes = MAX_REVIEW_SNAPSHOT_TOTAL_BYTES;
    let mut out = Vec::with_capacity(deduped.len());
    for input in deduped {
        let content_sha256 = input
            .content_sha256
            .as_deref()
            .map(validate_hash)
            .transpose()?;
        let (excerpt, excerpt_truncated) = if input.deleted {
            (None, false)
        } else {
            bound_excerpt(input.excerpt.as_deref(), &mut remaining_bytes)
        };
        out.push(ReviewSnapshotFile {
            resource: ResourceRef {
                root_id: input.resource.root_id.trim().to_owned(),
                relative_path: input.resource.relative_path.trim().to_owned(),
            },
            content_sha256,
            excerpt,
            deleted: input.deleted,
            excerpt_truncated,
        });
    }
    Ok((out, truncated))
}

fn bound_excerpt(raw: Option<&str>, remaining_total: &mut usize) -> (Option<String>, bool) {
    let Some(text) = raw else {
        return (None, false);
    };
    if text.as_bytes().contains(&0) {
        return (None, true);
    }
    let cap = MAX_REVIEW_SNAPSHOT_FILE_BYTES.min(*remaining_total);
    if cap == 0 {
        return (None, !text.is_empty());
    }
    if text.len() <= cap {
        *remaining_total -= text.len();
        return (Some(text.to_owned()), false);
    }
    let mut end = cap;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    *remaining_total -= end;
    (Some(text[..end].to_owned()), true)
}

fn validate_id(field: &str, value: &str) -> AppResult<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_ID_BYTES || trimmed.chars().any(char::is_control) {
        return Err(AppError::InvalidRequest(format!("invalid {field}")));
    }
    Ok(trimmed.to_owned())
}

fn validate_relative_path(value: &str) -> AppResult<String> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_ID_BYTES
        || trimmed.starts_with('/')
        || trimmed.contains('\\')
        || trimmed.chars().any(char::is_control)
        || trimmed.split('/').any(|seg| seg == ".." || seg.is_empty())
    {
        return Err(AppError::InvalidRequest("invalid relative_path".into()));
    }
    Ok(trimmed.to_owned())
}

fn validate_hash(value: &str) -> AppResult<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_HASH_BYTES || trimmed.chars().any(char::is_control)
    {
        return Err(AppError::InvalidRequest("invalid content_sha256".into()));
    }
    Ok(trimmed.to_owned())
}
