use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::{AppError, AppResult};

use crate::error::SqliteResultExt;

use super::annotations::{annotation_counts_for_chat, list_annotations};
use super::types::{validate_artifact_id, validate_path_segment};
use sage_core::artifacts::{
    ArtifactKind, ArtifactRecord, ArtifactSummary, ArtifactVersionSummary, MAX_ARTIFACTS_PER_CHAT,
    MAX_SEGMENT_BYTES, MAX_VERSIONS_PER_ARTIFACT,
};

pub(super) fn list_artifacts(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
) -> AppResult<Vec<ArtifactSummary>> {
    validate_path_segment("project_id", project_id, MAX_SEGMENT_BYTES)?;
    validate_path_segment("chat_id", chat_id, MAX_SEGMENT_BYTES)?;

    let counts = annotation_counts_for_chat(connection, project_id, chat_id)?;
    let mut statement = connection
        .prepare(
            "SELECT id, turn_id, title, kind, language, summary, actionable, version, created_at, updated_at
             FROM chat_artifacts
             WHERE project_id = ?1 AND chat_id = ?2
             ORDER BY updated_at DESC, rowid DESC
             LIMIT ?3",
        )
        .db()?;
    let rows = statement
        .query_map(
            params![project_id, chat_id, MAX_ARTIFACTS_PER_CHAT as i64],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, i64>(6)? != 0,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i64>(8)?,
                    row.get::<_, i64>(9)?,
                ))
            },
        )
        .db()?;

    let mut items = Vec::new();
    for row in rows {
        let (
            id,
            turn_id,
            title,
            kind_str,
            language,
            summary,
            actionable,
            version,
            created_at,
            updated_at,
        ) = row.db()?;
        let kind = ArtifactKind::parse(&kind_str)?;
        let (unresolved, resolved) = counts.get(&id).copied().unwrap_or((0, 0));
        items.push(ArtifactSummary {
            id,
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            turn_id,
            title,
            kind,
            language,
            summary,
            actionable,
            version,
            unresolved_annotation_count: unresolved,
            resolved_annotation_count: resolved,
            created_at,
            updated_at,
            file_path: None,
        });
    }
    Ok(items)
}

pub(super) fn read_artifact(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    artifact_id: &str,
    version: Option<i64>,
) -> AppResult<ArtifactRecord> {
    validate_path_segment("project_id", project_id, MAX_SEGMENT_BYTES)?;
    validate_path_segment("chat_id", chat_id, MAX_SEGMENT_BYTES)?;
    validate_artifact_id(artifact_id)?;

    let (
        turn_id,
        title,
        kind_str,
        language,
        summary,
        actionable,
        latest_version,
        created_at,
        updated_at,
    ) = connection
        .query_row(
            "SELECT turn_id, title, kind, language, summary, actionable, version, created_at, updated_at
             FROM chat_artifacts
             WHERE project_id = ?1 AND chat_id = ?2 AND id = ?3",
            params![project_id, chat_id, artifact_id],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)? != 0,
                    row.get::<_, i64>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i64>(8)?,
                ))
            },
        )
        .optional()
        .db()?
        .ok_or_else(|| {
            AppError::InvalidRequest(format!("artifact '{artifact_id}' was not found"))
        })?;
    let kind = ArtifactKind::parse(&kind_str)?;
    let requested_version = version.unwrap_or(latest_version);
    if !(1..=MAX_VERSIONS_PER_ARTIFACT).contains(&requested_version) {
        return Err(AppError::InvalidRequest(format!(
            "artifact version {requested_version} is out of range"
        )));
    }
    let content: String = connection
        .query_row(
            "SELECT content FROM artifact_versions
             WHERE project_id = ?1 AND chat_id = ?2 AND artifact_id = ?3 AND version = ?4",
            params![project_id, chat_id, artifact_id, requested_version],
            |row| row.get(0),
        )
        .optional()
        .db()?
        .ok_or_else(|| {
            AppError::InvalidRequest(format!(
                "version v{requested_version} of artifact '{artifact_id}' was not found"
            ))
        })?;

    let versions = list_versions(connection, project_id, chat_id, artifact_id)?;
    let annotations = list_annotations(connection, project_id, chat_id, artifact_id)?;
    let unresolved_annotations: Vec<_> = annotations
        .iter()
        .filter(|item| !item.resolved)
        .cloned()
        .collect();
    let unresolved_count = unresolved_annotations.len();
    let resolved_count = annotations.len().saturating_sub(unresolved_count);

    Ok(ArtifactRecord {
        summary: ArtifactSummary {
            id: artifact_id.to_owned(),
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            turn_id,
            title,
            kind,
            language,
            summary,
            actionable,
            version: latest_version,
            unresolved_annotation_count: unresolved_count,
            resolved_annotation_count: resolved_count,
            created_at,
            updated_at,
            file_path: None,
        },
        content,
        requested_version,
        versions,
        unresolved_annotations,
        annotations,
    })
}

fn list_versions(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    artifact_id: &str,
) -> AppResult<Vec<ArtifactVersionSummary>> {
    let mut stmt = connection
        .prepare(
            "SELECT version, title, summary, created_at
             FROM artifact_versions
             WHERE project_id = ?1 AND chat_id = ?2 AND artifact_id = ?3
             ORDER BY version DESC
             LIMIT ?4",
        )
        .db()?;
    let rows = stmt
        .query_map(
            params![project_id, chat_id, artifact_id, MAX_VERSIONS_PER_ARTIFACT],
            |row| {
                Ok(ArtifactVersionSummary {
                    version: row.get(0)?,
                    title: row.get(1)?,
                    summary: row.get(2)?,
                    created_at: row.get(3)?,
                })
            },
        )
        .db()?;
    let mut versions = Vec::new();
    for row in rows {
        versions.push(row.db()?);
    }
    Ok(versions)
}
