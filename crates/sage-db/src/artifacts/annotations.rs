use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sage_core::error::{AppError, AppResult};

use crate::error::SqliteResultExt;

use super::types::{
    validate_artifact_id, validate_bounded_text, validate_path_segment, validate_single_line_text,
};
use sage_core::artifacts::{
    ArtifactAnnotation, CreateAnnotationInput, MAX_ANNOTATION_ANCHOR_BYTES,
    MAX_ANNOTATION_COMMENT_BYTES, MAX_ANNOTATION_QUOTE_BYTES, MAX_ANNOTATIONS_PER_ARTIFACT,
    MAX_SEGMENT_BYTES,
};

pub(super) fn create_annotation(
    connection: &mut Connection,
    input: &CreateAnnotationInput,
) -> AppResult<ArtifactAnnotation> {
    validate_path_segment("project_id", &input.project_id, MAX_SEGMENT_BYTES)?;
    validate_path_segment("chat_id", &input.chat_id, MAX_SEGMENT_BYTES)?;
    validate_artifact_id(&input.artifact_id)?;
    validate_artifact_id(&input.id)?;
    let quote = validate_bounded_text("quote", &input.quote, MAX_ANNOTATION_QUOTE_BYTES, false)?;
    let anchor =
        validate_single_line_text("anchor", &input.anchor, MAX_ANNOTATION_ANCHOR_BYTES, true)?;
    let comment = validate_bounded_text(
        "comment",
        &input.comment,
        MAX_ANNOTATION_COMMENT_BYTES,
        false,
    )?;

    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .db()?;
    let latest_version: i64 = tx
        .query_row(
            "SELECT version FROM chat_artifacts WHERE project_id = ?1 AND chat_id = ?2 AND id = ?3",
            params![&input.project_id, &input.chat_id, &input.artifact_id],
            |row| row.get(0),
        )
        .optional()
        .db()?
        .ok_or_else(|| {
            AppError::InvalidRequest(format!("artifact '{}' was not found", input.artifact_id))
        })?;
    let count: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM artifact_annotations
             WHERE project_id = ?1 AND chat_id = ?2 AND artifact_id = ?3",
            params![&input.project_id, &input.chat_id, &input.artifact_id],
            |row| row.get(0),
        )
        .db()?;
    if count >= MAX_ANNOTATIONS_PER_ARTIFACT as i64 {
        return Err(AppError::ResourceLimit(format!(
            "maximum {MAX_ANNOTATIONS_PER_ARTIFACT} annotations reached for artifact '{}'",
            input.artifact_id
        )));
    }
    let version = input.version.unwrap_or(latest_version);
    if !(1..=latest_version).contains(&version) {
        return Err(AppError::InvalidRequest(format!(
            "annotation version v{version} does not exist"
        )));
    }

    tx.execute(
        "INSERT INTO artifact_annotations
         (id, project_id, chat_id, artifact_id, version, quote, anchor, comment, resolved, created_at, resolved_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9, NULL)",
        params![
            &input.id,
            &input.project_id,
            &input.chat_id,
            &input.artifact_id,
            version,
            &quote,
            &anchor,
            &comment,
            input.now_ms
        ],
    )
    .db()?;
    tx.commit().db()?;

    Ok(ArtifactAnnotation {
        id: input.id.clone(),
        project_id: input.project_id.clone(),
        chat_id: input.chat_id.clone(),
        artifact_id: input.artifact_id.clone(),
        version,
        quote,
        anchor,
        comment,
        resolved: false,
        created_at: input.now_ms,
        resolved_at: None,
    })
}

pub(super) fn update_annotation_comment(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    artifact_id: &str,
    annotation_id: &str,
    comment: &str,
) -> AppResult<bool> {
    validate_path_segment("project_id", project_id, MAX_SEGMENT_BYTES)?;
    validate_path_segment("chat_id", chat_id, MAX_SEGMENT_BYTES)?;
    validate_artifact_id(artifact_id)?;
    validate_artifact_id(annotation_id)?;
    let comment = validate_bounded_text("comment", comment, MAX_ANNOTATION_COMMENT_BYTES, false)?;
    let updated = connection
        .execute(
            "UPDATE artifact_annotations
             SET comment = ?5
             WHERE project_id = ?1 AND chat_id = ?2 AND artifact_id = ?3 AND id = ?4",
            params![project_id, chat_id, artifact_id, annotation_id, &comment],
        )
        .db()?;
    Ok(updated > 0)
}

pub(super) fn set_annotation_resolved(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    artifact_id: &str,
    annotation_id: &str,
    resolved: bool,
    now_ms: i64,
) -> AppResult<bool> {
    validate_path_segment("project_id", project_id, MAX_SEGMENT_BYTES)?;
    validate_path_segment("chat_id", chat_id, MAX_SEGMENT_BYTES)?;
    validate_artifact_id(artifact_id)?;
    validate_artifact_id(annotation_id)?;
    let resolved_at = resolved.then_some(now_ms);
    let updated = connection
        .execute(
            "UPDATE artifact_annotations
             SET resolved = ?5, resolved_at = ?6
             WHERE project_id = ?1 AND chat_id = ?2 AND artifact_id = ?3 AND id = ?4",
            params![
                project_id,
                chat_id,
                artifact_id,
                annotation_id,
                i64::from(resolved),
                resolved_at
            ],
        )
        .db()?;
    Ok(updated > 0)
}

pub(super) fn delete_annotation(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    artifact_id: &str,
    annotation_id: &str,
) -> AppResult<bool> {
    validate_path_segment("project_id", project_id, MAX_SEGMENT_BYTES)?;
    validate_path_segment("chat_id", chat_id, MAX_SEGMENT_BYTES)?;
    validate_artifact_id(artifact_id)?;
    validate_artifact_id(annotation_id)?;
    let deleted = connection
        .execute(
            "DELETE FROM artifact_annotations
             WHERE project_id = ?1 AND chat_id = ?2 AND artifact_id = ?3 AND id = ?4",
            params![project_id, chat_id, artifact_id, annotation_id],
        )
        .db()?;
    Ok(deleted > 0)
}

pub(super) fn list_annotations(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    artifact_id: &str,
) -> AppResult<Vec<ArtifactAnnotation>> {
    validate_path_segment("project_id", project_id, MAX_SEGMENT_BYTES)?;
    validate_path_segment("chat_id", chat_id, MAX_SEGMENT_BYTES)?;
    validate_artifact_id(artifact_id)?;
    let mut stmt = connection
        .prepare(
            "SELECT id, version, quote, anchor, comment, resolved, created_at, resolved_at
             FROM artifact_annotations
             WHERE project_id = ?1 AND chat_id = ?2 AND artifact_id = ?3
             ORDER BY resolved ASC, created_at ASC, rowid ASC
             LIMIT ?4",
        )
        .db()?;
    let rows = stmt
        .query_map(
            params![
                project_id,
                chat_id,
                artifact_id,
                MAX_ANNOTATIONS_PER_ARTIFACT as i64
            ],
            |row| {
                Ok(ArtifactAnnotation {
                    id: row.get(0)?,
                    project_id: project_id.to_owned(),
                    chat_id: chat_id.to_owned(),
                    artifact_id: artifact_id.to_owned(),
                    version: row.get(1)?,
                    quote: row.get(2)?,
                    anchor: row.get(3)?,
                    comment: row.get(4)?,
                    resolved: row.get::<_, i64>(5)? != 0,
                    created_at: row.get(6)?,
                    resolved_at: row.get(7)?,
                })
            },
        )
        .db()?;
    let mut annotations = Vec::new();
    for row in rows {
        annotations.push(row.db()?);
    }
    Ok(annotations)
}

pub(super) fn annotation_counts_for_chat(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
) -> AppResult<HashMap<String, (usize, usize)>> {
    let mut stmt = connection
        .prepare(
            "SELECT artifact_id,
                    SUM(CASE WHEN resolved = 0 THEN 1 ELSE 0 END),
                    SUM(CASE WHEN resolved = 1 THEN 1 ELSE 0 END)
             FROM artifact_annotations
             WHERE project_id = ?1 AND chat_id = ?2
             GROUP BY artifact_id",
        )
        .db()?;
    let rows = stmt
        .query_map(params![project_id, chat_id], |row| {
            let id: String = row.get(0)?;
            let unresolved: i64 = row.get(1)?;
            let resolved: i64 = row.get(2)?;
            Ok((
                id,
                (
                    usize::try_from(unresolved.max(0)).unwrap_or(0),
                    usize::try_from(resolved.max(0)).unwrap_or(0),
                ),
            ))
        })
        .db()?;
    let mut counts = HashMap::new();
    for row in rows {
        let (id, pair) = row.db()?;
        counts.insert(id, pair);
    }
    Ok(counts)
}
