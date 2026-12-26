use rusqlite::{Connection, TransactionBehavior, params};
use sage_core::error::{AppError, AppResult};

use crate::error::SqliteResultExt;
use crate::query::Query;

use super::read::read_artifact;
use super::types::{
    not_found, validate_artifact, validate_chat, validate_content, validate_single_line_text,
};
use sage_core::artifacts::{
    ArtifactKind, ArtifactRecord, CreateArtifactInput, MAX_ARTIFACTS_PER_CHAT, MAX_LANGUAGE_BYTES,
    MAX_SUMMARY_BYTES, MAX_TITLE_BYTES, MAX_VERSIONS_PER_ARTIFACT, UpdateArtifactInput,
};

const INSERT_VERSION: &str = "INSERT INTO artifact_versions
         (project_id, chat_id, artifact_id, version, title, summary, content, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)";

pub(super) fn create_artifact(
    connection: &mut Connection,
    input: &CreateArtifactInput,
) -> AppResult<ArtifactRecord> {
    validate_artifact(&input.project_id, &input.chat_id, &input.id)?;
    let title = validate_single_line_text("title", &input.title, MAX_TITLE_BYTES, false)?;
    let summary = validate_single_line_text("summary", &input.summary, MAX_SUMMARY_BYTES, true)?;
    let language = input
        .language
        .as_deref()
        .map(|raw| validate_single_line_text("language", raw, MAX_LANGUAGE_BYTES, true))
        .transpose()?
        .filter(|language| !language.is_empty());
    validate_content(&input.content)?;

    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .db()?;

    let existing: Option<(String, i64)> = tx.maybe(
        "SELECT kind, version FROM chat_artifacts
             WHERE project_id = ?1 AND chat_id = ?2 AND id = ?3",
        params![&input.project_id, &input.chat_id, &input.id],
        |row| row.try_into(),
    )?;

    let version = match existing {
        Some((existing_kind, current_version)) => {
            if ArtifactKind::parse(&existing_kind)? != input.kind {
                return Err(AppError::InvalidRequest(format!(
                    "artifact '{}' already exists with kind '{existing_kind}'",
                    input.id
                )));
            }
            let version = next_version(&input.id, current_version)?;
            tx.run(
                "UPDATE chat_artifacts
                 SET turn_id = COALESCE(?4, turn_id),
                     title = ?5,
                     language = COALESCE(?6, language),
                     summary = ?7,
                     actionable = ?8,
                     version = ?9,
                     updated_at = ?10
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
                    input.now_ms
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
                 (id, project_id, chat_id, turn_id, title, kind, language, summary, actionable, version, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, ?10, ?10)",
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
                    input.now_ms
                ],
            )?;
            1
        }
    };

    tx.run(
        INSERT_VERSION,
        params![
            input.project_id,
            input.chat_id,
            input.id,
            version,
            title,
            summary,
            input.content,
            input.now_ms
        ],
    )?;
    tx.commit().db()?;
    read_artifact(
        connection,
        &input.project_id,
        &input.chat_id,
        &input.id,
        None,
    )
}

pub(super) fn update_artifact(
    connection: &mut Connection,
    input: &UpdateArtifactInput,
) -> AppResult<ArtifactRecord> {
    validate_artifact(&input.project_id, &input.chat_id, &input.id)?;
    validate_content(&input.content)?;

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
        .ok_or_else(|| not_found(&input.id))?;

    let version = next_version(&input.id, current_version)?;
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
             updated_at = ?8
         WHERE project_id = ?1 AND chat_id = ?2 AND id = ?3",
        params![
            &input.project_id,
            &input.chat_id,
            &input.id,
            input.turn_id.as_deref(),
            &title,
            &summary,
            version,
            input.now_ms
        ],
    )?;

    tx.run(
        INSERT_VERSION,
        params![
            input.project_id,
            input.chat_id,
            input.id,
            version,
            title,
            summary,
            input.content,
            input.now_ms
        ],
    )?;
    tx.commit().db()?;
    read_artifact(
        connection,
        &input.project_id,
        &input.chat_id,
        &input.id,
        None,
    )
}

fn next_version(id: &str, current: i64) -> AppResult<i64> {
    if current >= MAX_VERSIONS_PER_ARTIFACT {
        return Err(AppError::ResourceLimit(format!(
            "maximum {MAX_VERSIONS_PER_ARTIFACT} versions reached for artifact '{id}'"
        )));
    }
    Ok(current + 1)
}

pub(super) fn purge_chat(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
) -> AppResult<usize> {
    validate_chat(project_id, chat_id)?;
    connection.run(
        "DELETE FROM chat_artifacts WHERE project_id = ?1 AND chat_id = ?2",
        params![project_id, chat_id],
    )
}
