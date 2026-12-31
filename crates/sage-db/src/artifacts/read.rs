use rusqlite::{Connection, params};
use sage_core::error::{AppError, AppResult};

use crate::error::SqliteResultExt;
use crate::query::Query;

use super::annotations::{annotation_counts_for_chat, list_annotations};
use super::types::{validate_artifact_id, validate_path_segment};
use sage_core::artifacts::{
    ArtifactKind, ArtifactRecord, ArtifactSummary, ArtifactVersionSummary, MAX_ARTIFACTS_PER_CHAT,
    MAX_SEGMENT_BYTES, MAX_VERSIONS_PER_ARTIFACT,
};

pub(super) const MAX_SEARCH_ARTIFACTS: usize = 50;

fn map_summary_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ArtifactSummary> {
    let kind_str: String = row.get(5)?;
    let kind = ArtifactKind::parse(&kind_str).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(
            5,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                err.to_string(),
            )),
        )
    })?;
    Ok(ArtifactSummary {
        id: row.get(0)?,
        project_id: row.get(1)?,
        chat_id: row.get(2)?,
        turn_id: row.get(3)?,
        title: row.get(4)?,
        kind,
        language: row.get(6)?,
        summary: row.get(7)?,
        actionable: row.get::<_, i64>(8)? != 0,
        version: row.get(9)?,
        unresolved_annotation_count: 0,
        resolved_annotation_count: 0,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
        file_path: None,
    })
}

pub(super) fn search_artifacts_filtered(
    connection: &Connection,
    query: &str,
    limit: usize,
    keep: impl Fn(&str, &str) -> bool,
) -> AppResult<Vec<ArtifactSummary>> {
    let cap = limit.clamp(1, MAX_SEARCH_ARTIFACTS);
    let needle = query.trim().to_lowercase();
    let mut stmt = connection
        .prepare(
            "SELECT id, project_id, chat_id, turn_id, title, kind, language, summary, actionable, version, created_at, updated_at
             FROM chat_artifacts
             ORDER BY updated_at DESC, rowid DESC",
        )
        .db()?;
    let rows = stmt.query_map([], map_summary_row).db()?;
    let mut title_hits: Vec<ArtifactSummary> = Vec::new();
    let mut other_hits: Vec<ArtifactSummary> = Vec::new();
    for row in rows {
        let item = row.db()?;
        if !keep(&item.project_id, &item.chat_id) {
            continue;
        }
        if needle.is_empty() {
            title_hits.push(item);
            if title_hits.len() >= cap {
                break;
            }
            continue;
        }
        if item.title.to_lowercase().contains(&needle) {
            title_hits.push(item);
            if title_hits.len() >= cap {
                break;
            }
            continue;
        }
        if other_hits.len() < cap {
            let matched = item.kind.as_str().contains(&needle)
                || item.summary.to_lowercase().contains(&needle)
                || item.id.to_lowercase().contains(&needle)
                || item
                    .language
                    .as_deref()
                    .is_some_and(|lang| lang.to_lowercase().contains(&needle));
            if matched {
                other_hits.push(item);
            }
        }
    }
    if !needle.is_empty() {
        let sort_hits = |hits: &mut Vec<ArtifactSummary>| {
            hits.sort_by(|a, b| {
                b.updated_at
                    .cmp(&a.updated_at)
                    .then_with(|| a.id.cmp(&b.id))
            });
        };
        sort_hits(&mut title_hits);
        sort_hits(&mut other_hits);
        let remaining = cap.saturating_sub(title_hits.len());
        title_hits.extend(other_hits.into_iter().take(remaining));
    }
    Ok(title_hits)
}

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
        .maybe(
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
        )?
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
        .maybe(
            "SELECT COALESCE(p.content, v.content)
             FROM artifact_versions v
             LEFT JOIN artifact_payloads p ON p.id = v.payload_id
             WHERE v.project_id = ?1 AND v.chat_id = ?2 AND v.artifact_id = ?3 AND v.version = ?4",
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
