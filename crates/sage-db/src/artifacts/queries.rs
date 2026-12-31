use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use sage_core::artifacts::{
    ArtifactKind, ArtifactRecord, CreateArtifactInput, MAX_ARTIFACTS_PER_CHAT, MAX_LANGUAGE_BYTES,
    MAX_SEGMENT_BYTES, MAX_SUMMARY_BYTES, MAX_TITLE_BYTES, MAX_VERSIONS_PER_ARTIFACT,
    UpdateArtifactInput,
};
use sage_core::error::{AppError, AppResult};
use sha2::{Digest, Sha256};

use crate::error::SqliteResultExt;
use crate::query::Query;

use super::read::read_artifact;
use super::types::{
    validate_artifact_id, validate_content, validate_path_segment, validate_single_line_text,
};

pub(super) fn create_artifact(
    connection: &mut Connection,
    input: &CreateArtifactInput,
) -> AppResult<ArtifactRecord> {
    validate_path_segment("project_id", &input.project_id, MAX_SEGMENT_BYTES)?;
    validate_path_segment("chat_id", &input.chat_id, MAX_SEGMENT_BYTES)?;
    validate_artifact_id(&input.id)?;
    let title = validate_single_line_text("title", &input.title, MAX_TITLE_BYTES, false)?;
    let summary = validate_single_line_text("summary", &input.summary, MAX_SUMMARY_BYTES, true)?;
    let language = match input.language.as_deref() {
        Some(raw) => {
            let normalized = validate_single_line_text("language", raw, MAX_LANGUAGE_BYTES, true)?;
            (!normalized.is_empty()).then_some(normalized)
        }
        None => None,
    };
    validate_content(&input.content)?;

    let trimmed_sha = sha256_hex(input.content.trim().as_bytes());
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .db()?;

    let existing: Option<(String, i64)> = tx.maybe(
        "SELECT kind, version FROM chat_artifacts
             WHERE project_id = ?1 AND chat_id = ?2 AND id = ?3",
        params![&input.project_id, &input.chat_id, &input.id],
        |row| row.try_into(),
    )?;

    let next_version = match existing {
        Some((existing_kind, current_version)) => {
            if ArtifactKind::parse(&existing_kind)? != input.kind {
                return Err(AppError::InvalidRequest(format!(
                    "artifact '{}' already exists with kind '{existing_kind}'",
                    input.id
                )));
            }
            if current_version >= MAX_VERSIONS_PER_ARTIFACT {
                return Err(AppError::ResourceLimit(format!(
                    "maximum {MAX_VERSIONS_PER_ARTIFACT} versions reached for artifact '{}'",
                    input.id
                )));
            }
            let version = current_version + 1;
            tx.run(
                "UPDATE chat_artifacts
                 SET turn_id = COALESCE(?4, turn_id),
                     title = ?5,
                     language = COALESCE(?6, language),
                     summary = ?7,
                     actionable = ?8,
                     version = ?9,
                     updated_at = ?10,
                     content_sha256 = ?11
                 WHERE project_id = ?1 AND chat_id = ?2 AND id = ?3",
                params![
                    &input.project_id,
                    &input.chat_id,
                    &input.id,
                    input.turn_id.as_deref(),
                    &title,
                    language.as_deref(),
                    &summary,
                    i64::from(input.actionable),
                    version,
                    input.now_ms,
                    &trimmed_sha,
                ],
            )?;
            version
        }
        None => {
            let count: i64 = tx.one(
                "SELECT COUNT(*) FROM chat_artifacts WHERE project_id = ?1 AND chat_id = ?2",
                params![&input.project_id, &input.chat_id],
                |row| row.get(0),
            )?;
            if count >= MAX_ARTIFACTS_PER_CHAT as i64 {
                return Err(AppError::ResourceLimit(format!(
                    "maximum {MAX_ARTIFACTS_PER_CHAT} artifacts reached for this chat"
                )));
            }
            tx.run(
                "INSERT INTO chat_artifacts
                 (id, project_id, chat_id, turn_id, title, kind, language, summary, actionable, version, created_at, updated_at, content_sha256)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, ?10, ?10, ?11)",
                params![
                    &input.id,
                    &input.project_id,
                    &input.chat_id,
                    input.turn_id.as_deref(),
                    &title,
                    input.kind.as_str(),
                    language.as_deref(),
                    &summary,
                    i64::from(input.actionable),
                    input.now_ms,
                    &trimmed_sha,
                ],
            )?;
            1
        }
    };

    let version = NewVersion {
        project_id: &input.project_id,
        chat_id: &input.chat_id,
        id: &input.id,
        version: next_version,
        title: &title,
        summary: &summary,
        content: &input.content,
        now_ms: input.now_ms,
    };
    version.insert(&tx)?;
    tx.commit().db()?;
    version.read_back(connection)
}

pub(super) fn update_artifact(
    connection: &mut Connection,
    input: &UpdateArtifactInput,
) -> AppResult<ArtifactRecord> {
    validate_path_segment("project_id", &input.project_id, MAX_SEGMENT_BYTES)?;
    validate_path_segment("chat_id", &input.chat_id, MAX_SEGMENT_BYTES)?;
    validate_artifact_id(&input.id)?;
    validate_content(&input.content)?;

    let trimmed_sha = sha256_hex(input.content.trim().as_bytes());
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .db()?;
    let (current_version, existing_title, existing_summary): (i64, String, String) = tx
        .maybe(
            "SELECT version, title, summary FROM chat_artifacts
             WHERE project_id = ?1 AND chat_id = ?2 AND id = ?3",
            params![&input.project_id, &input.chat_id, &input.id],
            |row| row.try_into(),
        )?
        .ok_or_else(|| {
            AppError::InvalidRequest(format!("artifact '{}' was not found", input.id))
        })?;

    if current_version >= MAX_VERSIONS_PER_ARTIFACT {
        return Err(AppError::ResourceLimit(format!(
            "maximum {MAX_VERSIONS_PER_ARTIFACT} versions reached for artifact '{}'",
            input.id
        )));
    }
    let next_version = current_version + 1;
    let title = match input.title.as_deref() {
        Some(value) => validate_single_line_text("title", value, MAX_TITLE_BYTES, false)?,
        None => existing_title,
    };
    let summary = match input.summary.as_deref() {
        Some(value) => validate_single_line_text("summary", value, MAX_SUMMARY_BYTES, true)?,
        None => existing_summary,
    };

    tx.run(
        "UPDATE chat_artifacts
         SET turn_id = COALESCE(?4, turn_id),
             title = ?5,
             summary = ?6,
             version = ?7,
             updated_at = ?8,
             content_sha256 = ?9
         WHERE project_id = ?1 AND chat_id = ?2 AND id = ?3",
        params![
            &input.project_id,
            &input.chat_id,
            &input.id,
            input.turn_id.as_deref(),
            &title,
            &summary,
            next_version,
            input.now_ms,
            &trimmed_sha,
        ],
    )?;

    let version = NewVersion {
        project_id: &input.project_id,
        chat_id: &input.chat_id,
        id: &input.id,
        version: next_version,
        title: &title,
        summary: &summary,
        content: &input.content,
        now_ms: input.now_ms,
    };
    version.insert(&tx)?;
    tx.commit().db()?;
    version.read_back(connection)
}

struct NewVersion<'a> {
    project_id: &'a str,
    chat_id: &'a str,
    id: &'a str,
    version: i64,
    title: &'a str,
    summary: &'a str,
    content: &'a str,
    now_ms: i64,
}

impl NewVersion<'_> {
    fn insert(&self, tx: &Transaction<'_>) -> AppResult<()> {
        let payload_id = resolve_or_insert_payload(tx, self.content)?;
        tx.run(
            "INSERT INTO artifact_versions
             (project_id, chat_id, artifact_id, version, title, summary, content, created_at, payload_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, '', ?7, ?8)",
            params![
                self.project_id,
                self.chat_id,
                self.id,
                self.version,
                self.title,
                self.summary,
                self.now_ms,
                payload_id,
            ],
        )?;
        Ok(())
    }

    fn read_back(&self, connection: &Connection) -> AppResult<ArtifactRecord> {
        read_artifact(connection, self.project_id, self.chat_id, self.id, None)
    }
}

/// Collision-safe content-addressed lookup into `artifact_payloads`: checks both
/// `(sha256, byte_len)` and exact byte equality before reusing an existing `id`.
fn resolve_or_insert_payload(tx: &Transaction<'_>, content: &str) -> AppResult<i64> {
    let sha256 = sha256_hex(content.as_bytes());
    let byte_len = i64::try_from(content.len()).unwrap_or(i64::MAX);
    {
        let mut stmt = tx
            .prepare_cached(
                "SELECT id, content FROM artifact_payloads
                 WHERE sha256 = ?1 AND byte_len = ?2
                 ORDER BY id ASC",
            )
            .db()?;
        let mut rows = stmt.query(params![&sha256, byte_len]).db()?;
        while let Some(row) = rows.next().db()? {
            let id: i64 = row.get(0).db()?;
            let existing: String = row.get(1).db()?;
            if existing == content {
                return Ok(id);
            }
        }
    }
    tx.run(
        "INSERT INTO artifact_payloads (sha256, byte_len, content) VALUES (?1, ?2, ?3)",
        params![&sha256, byte_len, content],
    )?;
    Ok(tx.last_insert_rowid())
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(super) fn purge_chat(
    connection: &mut Connection,
    project_id: &str,
    chat_id: &str,
) -> AppResult<usize> {
    validate_path_segment("project_id", project_id, MAX_SEGMENT_BYTES)?;
    validate_path_segment("chat_id", chat_id, MAX_SEGMENT_BYTES)?;
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .db()?;
    let candidate_payloads: Vec<i64> = tx.values(
        "SELECT DISTINCT payload_id FROM artifact_versions
         WHERE project_id = ?1 AND chat_id = ?2 AND payload_id IS NOT NULL",
        params![project_id, chat_id],
    )?;
    let deleted = tx.run(
        "DELETE FROM chat_artifacts WHERE project_id = ?1 AND chat_id = ?2",
        params![project_id, chat_id],
    )?;
    for payload_id in candidate_payloads {
        tx.run(
            "DELETE FROM artifact_payloads
             WHERE id = ?1
               AND NOT EXISTS (SELECT 1 FROM artifact_versions WHERE payload_id = ?1)",
            params![payload_id],
        )?;
    }
    tx.commit().db()?;
    Ok(deleted)
}

pub(super) fn move_chat(
    connection: &mut Connection,
    source_project_id: &str,
    target_project_id: &str,
    chat_id: &str,
) -> AppResult<usize> {
    validate_path_segment("project_id", source_project_id, MAX_SEGMENT_BYTES)?;
    validate_path_segment("project_id", target_project_id, MAX_SEGMENT_BYTES)?;
    validate_path_segment("chat_id", chat_id, MAX_SEGMENT_BYTES)?;
    if source_project_id == target_project_id {
        return Ok(0);
    }
    connection.script("PRAGMA foreign_keys = OFF;")?;
    let step = (|| -> AppResult<usize> {
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .db()?;
        let moved = tx.run(
            "UPDATE chat_artifacts SET project_id = ?2 WHERE project_id = ?1 AND chat_id = ?3",
            params![source_project_id, target_project_id, chat_id],
        )?;
        if moved > 0 {
            tx.run(
                "UPDATE artifact_versions SET project_id = ?2 WHERE project_id = ?1 AND chat_id = ?3",
                params![source_project_id, target_project_id, chat_id],
            )?;
            tx.run(
                "UPDATE artifact_annotations SET project_id = ?2 WHERE project_id = ?1 AND chat_id = ?3",
                params![source_project_id, target_project_id, chat_id],
            )?;
        }
        tx.commit().db()?;
        Ok(moved)
    })();
    let _ = connection.script("PRAGMA foreign_keys = ON;");
    step
}
