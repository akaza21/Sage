use rusqlite::{Connection, Result, Row, params};
use sage_core::error::{AppError, AppResult};

use crate::query::Query;

use super::annotations::{annotation_counts_for_chat, list_annotations};
use super::types::{not_found, validate_artifact, validate_chat};
use sage_core::artifacts::{
    ArtifactKind, ArtifactRecord, ArtifactSummary, ArtifactVersionSummary, MAX_ARTIFACTS_PER_CHAT,
    MAX_VERSIONS_PER_ARTIFACT,
};

pub(super) fn list_artifacts(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
) -> AppResult<Vec<ArtifactSummary>> {
    validate_chat(project_id, chat_id)?;

    let mut counts = annotation_counts_for_chat(connection, project_id, chat_id)?;
    let summaries = connection.rows(
        &format!(
            "{SELECT_SUMMARY} WHERE project_id = ?1 AND chat_id = ?2
             ORDER BY updated_at DESC, rowid DESC
             LIMIT ?3"
        ),
        params![project_id, chat_id, MAX_ARTIFACTS_PER_CHAT as i64],
        summary,
    )?;
    summaries
        .into_iter()
        .map(|summary| {
            let mut summary = summary?;
            (
                summary.unresolved_annotation_count,
                summary.resolved_annotation_count,
            ) = counts.remove(&summary.id).unwrap_or_default();
            Ok(summary)
        })
        .collect()
}

const SELECT_SUMMARY: &str =
    "SELECT id, project_id, chat_id, turn_id, title, kind, language, summary,
       actionable, version, created_at, updated_at
     FROM chat_artifacts";

fn summary(row: &Row<'_>) -> Result<AppResult<ArtifactSummary>> {
    let kind = match ArtifactKind::parse(&row.get::<_, String>(5)?) {
        Ok(kind) => kind,
        Err(unknown) => return Ok(Err(unknown)),
    };
    Ok(Ok(ArtifactSummary {
        id: row.get(0)?,
        project_id: row.get(1)?,
        chat_id: row.get(2)?,
        turn_id: row.get(3)?,
        title: row.get(4)?,
        kind,
        language: row.get(6)?,
        summary: row.get(7)?,
        actionable: row.get(8)?,
        version: row.get(9)?,
        unresolved_annotation_count: 0,
        resolved_annotation_count: 0,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
        file_path: None,
    }))
}

pub(super) fn read_artifact(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    artifact_id: &str,
    version: Option<i64>,
) -> AppResult<ArtifactRecord> {
    validate_artifact(project_id, chat_id, artifact_id)?;

    let mut summary = connection
        .maybe(
            &format!("{SELECT_SUMMARY} WHERE project_id = ?1 AND chat_id = ?2 AND id = ?3"),
            params![project_id, chat_id, artifact_id],
            summary,
        )?
        .ok_or_else(|| not_found(artifact_id))??;
    let requested_version = version.unwrap_or(summary.version);
    if !(1..=MAX_VERSIONS_PER_ARTIFACT).contains(&requested_version) {
        return Err(AppError::InvalidRequest(format!(
            "artifact version {requested_version} is out of range"
        )));
    }
    let content: String = connection
        .maybe(
            "SELECT content FROM artifact_versions
             WHERE project_id = ?1 AND chat_id = ?2 AND artifact_id = ?3 AND version = ?4",
            params![project_id, chat_id, artifact_id, requested_version],
            |row| row.get(0),
        )?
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
    summary.unresolved_annotation_count = unresolved_annotations.len();
    summary.resolved_annotation_count = annotations.len() - unresolved_annotations.len();

    Ok(ArtifactRecord {
        summary,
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
    connection.rows(
        "SELECT version, title, summary, created_at
             FROM artifact_versions
             WHERE project_id = ?1 AND chat_id = ?2 AND artifact_id = ?3
             ORDER BY version DESC
             LIMIT ?4",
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
}
