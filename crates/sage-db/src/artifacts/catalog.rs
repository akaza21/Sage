//! Metadata-only Overview, bounded cursor-preserving discovery, and chat-scoped search (#1386/#1387).

use std::collections::HashMap;

use rusqlite::{Connection, params};
use sage_core::artifacts::{
    ArtifactKind, ArtifactSummary, MAX_ARTIFACTS_PER_CHAT, MAX_SEGMENT_BYTES,
};
use sage_core::error::AppResult;

use crate::error::SqliteResultExt;
use crate::query::Query;

use super::annotations::annotation_counts_for_chat;
use super::types::{validate_artifact_id, validate_path_segment};

const MAX_CONTENT_SEARCH_PREFIX_CHARS: i64 = 2048;

/// Metadata-only Overview snapshot for a single chat (zero artifact body reads).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatArtifactOverview {
    pub total_count: usize,
    pub unresolved_annotation_total: usize,
    pub resolved_annotation_total: usize,
    pub top_items: Vec<ArtifactSummary>,
}

/// Keyset pagination cursor for bounded artifact discovery (`updated_at DESC, id ASC`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactListCursor {
    pub updated_at: i64,
    pub id: String,
}

/// One bounded page of metadata-only artifact summaries with preserved continuation cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactListPage {
    pub items: Vec<ArtifactSummary>,
    pub next_cursor: Option<ArtifactListCursor>,
    pub has_more: bool,
}

pub(super) fn count_artifacts(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
) -> AppResult<usize> {
    validate_path_segment("project_id", project_id, MAX_SEGMENT_BYTES)?;
    validate_path_segment("chat_id", chat_id, MAX_SEGMENT_BYTES)?;
    let count: i64 = connection.one(
        "SELECT COUNT(*) FROM chat_artifacts WHERE project_id = ?1 AND chat_id = ?2",
        params![project_id, chat_id],
        |row| row.get(0),
    )?;
    Ok(usize::try_from(count.max(0)).unwrap_or(0))
}

pub(super) fn chat_artifact_overview(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    top_limit: usize,
) -> AppResult<ChatArtifactOverview> {
    let total_count = count_artifacts(connection, project_id, chat_id)?;
    let counts = annotation_counts_for_chat(connection, project_id, chat_id)?;
    let mut unresolved_annotation_total = 0usize;
    let mut resolved_annotation_total = 0usize;
    for &(unresolved, resolved) in counts.values() {
        unresolved_annotation_total = unresolved_annotation_total.saturating_add(unresolved);
        resolved_annotation_total = resolved_annotation_total.saturating_add(resolved);
    }
    let cap = top_limit.min(MAX_ARTIFACTS_PER_CHAT);
    let top_items = if cap == 0 || total_count == 0 {
        Vec::new()
    } else {
        query_summary_window(connection, project_id, chat_id, None, cap, &counts)?
    };
    Ok(ChatArtifactOverview {
        total_count,
        unresolved_annotation_total,
        resolved_annotation_total,
        top_items,
    })
}

pub(super) fn list_artifacts_page(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    cursor: Option<&ArtifactListCursor>,
    limit: usize,
) -> AppResult<ArtifactListPage> {
    validate_path_segment("project_id", project_id, MAX_SEGMENT_BYTES)?;
    validate_path_segment("chat_id", chat_id, MAX_SEGMENT_BYTES)?;
    if let Some(cursor) = cursor {
        validate_artifact_id(&cursor.id)?;
    }
    let cap = limit.clamp(1, MAX_ARTIFACTS_PER_CHAT);
    let counts = annotation_counts_for_chat(connection, project_id, chat_id)?;
    let mut items = query_summary_window(
        connection,
        project_id,
        chat_id,
        cursor,
        cap.saturating_add(1),
        &counts,
    )?;
    let has_more = items.len() > cap;
    if has_more {
        items.truncate(cap);
    }
    let next_cursor = if has_more {
        items.last().map(|last| ArtifactListCursor {
            updated_at: last.updated_at,
            id: last.id.clone(),
        })
    } else {
        None
    };
    Ok(ArtifactListPage {
        items,
        next_cursor,
        has_more,
    })
}

pub(super) fn list_artifact_content_digests(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
) -> AppResult<HashMap<String, String>> {
    validate_path_segment("project_id", project_id, MAX_SEGMENT_BYTES)?;
    validate_path_segment("chat_id", chat_id, MAX_SEGMENT_BYTES)?;
    let rows = connection.rows(
        "SELECT a.id, COALESCE(a.content_sha256, p.sha256)
         FROM chat_artifacts a
         LEFT JOIN artifact_versions v
           ON v.project_id = a.project_id
          AND v.chat_id = a.chat_id
          AND v.artifact_id = a.id
          AND v.version = a.version
         LEFT JOIN artifact_payloads p ON p.id = v.payload_id
         WHERE a.project_id = ?1 AND a.chat_id = ?2
         LIMIT ?3",
        params![project_id, chat_id, MAX_ARTIFACTS_PER_CHAT as i64],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
    )?;
    let mut digests = HashMap::with_capacity(rows.len());
    for (id, sha) in rows {
        if let Some(sha) = sha
            && !sha.is_empty()
        {
            digests.insert(id, sha);
        }
    }
    Ok(digests)
}

pub(super) fn search_chat_artifact_ids(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    query: &str,
    limit: usize,
) -> AppResult<Vec<String>> {
    validate_path_segment("project_id", project_id, MAX_SEGMENT_BYTES)?;
    validate_path_segment("chat_id", chat_id, MAX_SEGMENT_BYTES)?;
    let cap = limit.clamp(1, MAX_ARTIFACTS_PER_CHAT);
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return connection.values(
            "SELECT id FROM chat_artifacts
             WHERE project_id = ?1 AND chat_id = ?2
             ORDER BY updated_at DESC, id ASC
             LIMIT ?3",
            params![project_id, chat_id, cap as i64],
        );
    }

    let meta_rows = connection.rows(
        "SELECT id, title, kind, language, summary, version, updated_at
         FROM chat_artifacts
         WHERE project_id = ?1 AND chat_id = ?2
         ORDER BY updated_at DESC, id ASC
         LIMIT ?3",
        params![project_id, chat_id, MAX_ARTIFACTS_PER_CHAT as i64],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
            ))
        },
    )?;

    let mut title_hits: Vec<String> = Vec::new();
    let mut other_hits: Vec<String> = Vec::new();
    let mut content_candidates: Vec<(String, i64)> = Vec::new();
    for (id, title, kind, language, summary, version, _updated_at) in meta_rows {
        if title.to_lowercase().contains(&needle) {
            title_hits.push(id);
            continue;
        }
        let meta_matched = kind.to_lowercase().contains(&needle)
            || summary.to_lowercase().contains(&needle)
            || id.to_lowercase().contains(&needle)
            || language
                .as_deref()
                .is_some_and(|lang| lang.to_lowercase().contains(&needle));
        if meta_matched {
            other_hits.push(id);
        } else {
            content_candidates.push((id, version));
        }
    }

    if title_hits.len() < cap && !content_candidates.is_empty() {
        let mut stmt = connection
            .prepare_cached(
                "SELECT substr(COALESCE(p.content, v.content), 1, ?5)
                 FROM artifact_versions v
                 LEFT JOIN artifact_payloads p ON p.id = v.payload_id
                 WHERE v.project_id = ?1 AND v.chat_id = ?2 AND v.artifact_id = ?3 AND v.version = ?4",
            )
            .db()?;
        for (id, version) in content_candidates {
            if title_hits.len().saturating_add(other_hits.len()) >= cap {
                break;
            }
            let prefix: Option<String> = stmt
                .query_row(
                    params![
                        project_id,
                        chat_id,
                        &id,
                        version,
                        MAX_CONTENT_SEARCH_PREFIX_CHARS
                    ],
                    |row| row.get(0),
                )
                .ok();
            if prefix
                .as_deref()
                .is_some_and(|text| text.to_lowercase().contains(&needle))
            {
                other_hits.push(id);
            }
        }
    }

    let remaining = cap.saturating_sub(title_hits.len());
    title_hits.truncate(cap);
    title_hits.extend(other_hits.into_iter().take(remaining));
    Ok(title_hits)
}

fn query_summary_window(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    cursor: Option<&ArtifactListCursor>,
    limit: usize,
    counts: &HashMap<String, (usize, usize)>,
) -> AppResult<Vec<ArtifactSummary>> {
    let raw_rows = match cursor {
        None => connection.rows(
            "SELECT id, turn_id, title, kind, language, summary, actionable, version, created_at, updated_at
             FROM chat_artifacts
             WHERE project_id = ?1 AND chat_id = ?2
             ORDER BY updated_at DESC, id ASC
             LIMIT ?3",
            params![project_id, chat_id, limit as i64],
            extract_summary_tuple,
        )?,
        Some(cursor) => connection.rows(
            "SELECT id, turn_id, title, kind, language, summary, actionable, version, created_at, updated_at
             FROM chat_artifacts
             WHERE project_id = ?1 AND chat_id = ?2
               AND (updated_at < ?3 OR (updated_at = ?3 AND id > ?4))
             ORDER BY updated_at DESC, id ASC
             LIMIT ?5",
            params![
                project_id,
                chat_id,
                cursor.updated_at,
                &cursor.id,
                limit as i64
            ],
            extract_summary_tuple,
        )?,
    };

    let mut items = Vec::with_capacity(raw_rows.len());
    for (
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
    ) in raw_rows
    {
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

type RawSummaryRow = (
    String,
    Option<String>,
    String,
    String,
    Option<String>,
    String,
    bool,
    i64,
    i64,
    i64,
);

fn extract_summary_tuple(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawSummaryRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get::<_, i64>(6)? != 0,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
    ))
}
