use std::collections::HashMap;

use rusqlite::{Connection, TransactionBehavior, params};
use sage_core::error::{AppError, AppResult};

use crate::error::SqliteResultExt;
use crate::query::Query;

use super::types::{
    validate_artifact_id, validate_bounded_text, validate_path_segment, validate_single_line_text,
};
use sage_core::artifacts::{
    ALLOWED_ANNOTATION_ANCHOR_KINDS, ArtifactAnnotation, CreateAnnotationInput,
    MAX_ANNOTATION_ANCHOR_BYTES, MAX_ANNOTATION_ANCHOR_JSON_BYTES, MAX_ANNOTATION_COMMENT_BYTES,
    MAX_ANNOTATION_QUOTE_BYTES, MAX_ANNOTATIONS_PER_ARTIFACT, MAX_SEGMENT_BYTES, SpatialAnchor,
    is_valid_annotation_anchor_json,
};

fn validate_anchor_meta(
    kind: Option<&str>,
    json: Option<&str>,
) -> AppResult<(String, Option<String>)> {
    let kind = kind
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("text")
        .to_ascii_lowercase();
    if !ALLOWED_ANNOTATION_ANCHOR_KINDS.contains(&kind.as_str()) {
        return Err(AppError::InvalidRequest(format!(
            "unsupported annotation anchor_kind '{kind}'"
        )));
    }
    let json = match json.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            if raw.len() > MAX_ANNOTATION_ANCHOR_JSON_BYTES || raw.contains('\0') {
                return Err(AppError::InvalidRequest(format!(
                    "anchor_json exceeds {MAX_ANNOTATION_ANCHOR_JSON_BYTES} bytes or contains NUL"
                )));
            }
            Some(raw.to_owned())
        }
        None => None,
    };
    if matches!(kind.as_str(), "pin" | "rect")
        && SpatialAnchor::parse(&kind, json.as_deref()).is_none()
    {
        return Err(AppError::InvalidRequest(
            "spatial pin/rect annotation requires valid normalized anchor_json".into(),
        ));
    }
    if kind == "widget"
        && let Some(raw) = json.as_deref()
        && !is_valid_annotation_anchor_json(raw)
    {
        return Err(AppError::InvalidRequest(
            "widget annotation anchor_json must be valid JSON".into(),
        ));
    }
    Ok((kind, json))
}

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
    let (anchor_kind, anchor_json) =
        validate_anchor_meta(input.anchor_kind.as_deref(), input.anchor_json.as_deref())?;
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
        .maybe(
            "SELECT version FROM chat_artifacts WHERE project_id = ?1 AND chat_id = ?2 AND id = ?3",
            params![&input.project_id, &input.chat_id, &input.artifact_id],
            |row| row.get(0),
        )?
        .ok_or_else(|| {
            AppError::InvalidRequest(format!("artifact '{}' was not found", input.artifact_id))
        })?;
    let count: i64 = tx.one(
        "SELECT COUNT(*) FROM artifact_annotations
             WHERE project_id = ?1 AND chat_id = ?2 AND artifact_id = ?3",
        params![&input.project_id, &input.chat_id, &input.artifact_id],
        |row| row.get(0),
    )?;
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

    tx.run(
        "INSERT INTO artifact_annotations
         (id, project_id, chat_id, artifact_id, version, quote, anchor, anchor_kind, anchor_json, comment, resolved, created_at, resolved_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, ?11, NULL)",
        params![
            &input.id,
            &input.project_id,
            &input.chat_id,
            &input.artifact_id,
            version,
            &quote,
            &anchor,
            &anchor_kind,
            anchor_json.as_deref(),
            &comment,
            input.now_ms
        ],
    )?;
    tx.commit().db()?;

    Ok(ArtifactAnnotation {
        id: input.id.clone(),
        project_id: input.project_id.clone(),
        chat_id: input.chat_id.clone(),
        artifact_id: input.artifact_id.clone(),
        version,
        quote,
        anchor,
        anchor_kind,
        anchor_json,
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
    let updated = connection.run(
        "UPDATE artifact_annotations
             SET comment = ?5
             WHERE project_id = ?1 AND chat_id = ?2 AND artifact_id = ?3 AND id = ?4",
        params![project_id, chat_id, artifact_id, annotation_id, &comment],
    )?;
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
    let updated = connection.run(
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
    )?;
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
    let deleted = connection.run(
        "DELETE FROM artifact_annotations
             WHERE project_id = ?1 AND chat_id = ?2 AND artifact_id = ?3 AND id = ?4",
        params![project_id, chat_id, artifact_id, annotation_id],
    )?;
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
    connection.rows(
        "SELECT id, version, quote, anchor, anchor_kind, anchor_json, comment, resolved, created_at, resolved_at
             FROM artifact_annotations
             WHERE project_id = ?1 AND chat_id = ?2 AND artifact_id = ?3
             ORDER BY resolved ASC, created_at ASC, rowid ASC
             LIMIT ?4",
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
                anchor_kind: row.get(4)?,
                anchor_json: row.get(5)?,
                comment: row.get(6)?,
                resolved: row.get::<_, i64>(7)? != 0,
                created_at: row.get(8)?,
                resolved_at: row.get(9)?,
            })
        },
    )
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
