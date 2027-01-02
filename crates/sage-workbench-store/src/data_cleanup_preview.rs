//! Read-only, 256-row paged reclaimable-storage preview (#1431).
//!
//! Computes exact logical quota deltas, prompt image bytes, and shared-blob /
//! shared-payload deduplicated artifact bytes via `ArtifactStore::preview_reclaimable_for_chats`
//! without mutating any database or filesystem state and without promising that
//! SQLite will immediately shrink on disk.

use std::{
    collections::{HashMap, HashSet},
    fs,
};

use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_core::files::reject_path_alias;
use sage_db::{artifacts::ArtifactCleanupPreview, database::Database, query::Query};

use crate::{
    chat_rows::validate_chat_identifier,
    data_cleanup::{CleanupScope, scope_condition},
    data_cleanup_stale::stale_projects,
};

const PREVIEW_PAGE: i64 = 256;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CleanupPreview {
    pub project_id: String,
    pub scope: Option<CleanupScope>,
    pub eligible_chats: u64,
    pub eligible_roots: u64,
    pub skipped_active: u64,
    pub skipped_pinned: u64,
    pub skipped_dirty_or_linked: u64,
    pub skipped_fork_parents: u64,
    pub sessions_freed: u64,
    pub turns_freed: u64,
    pub items_freed: u64,
    pub item_bytes_freed: u64,
    pub facts_freed: u64,
    pub fact_bytes_freed: u64,
    pub payload_bytes_freed: u64,
    pub child_snapshot_bytes_freed: u64,
    pub prompt_image_files: u64,
    pub prompt_image_bytes: u64,
    pub artifacts: ArtifactCleanupPreview,
    /// SQLite returns deleted pages to its freelist rather than immediately
    /// shrinking file size on disk; always `false` so UI discloses this clearly.
    pub sqlite_shrink_guaranteed: bool,
    pub pages_scanned: usize,
}

impl CleanupPreview {
    pub fn total_reclaimable_external_bytes(&self) -> u64 {
        self.prompt_image_bytes
            .saturating_add(self.artifacts.reclaimable_mirror_bytes)
            .saturating_add(self.artifacts.reclaimable_blob_bytes)
    }

    pub fn freelist_disclosure(&self) -> &'static str {
        "Deleting chats frees logical quota immediately and removes external mirrors, prompt images, and unshared media blobs; SQLite returns freed database pages to its freelist for reuse rather than immediately shrinking sage.db."
    }
}

/// Computes a strictly read-only reclaimable-storage preview for `project`
/// under `scope`, walking chats in 256-row pages without decoding item bodies
/// and deduplicating shared media blobs & artifact payloads (#1431).
pub fn preview_cleanup(
    database: &Database,
    project: &str,
    scope: CleanupScope,
) -> AppResult<CleanupPreview> {
    let (mut preview, expanded_ids) = collect_project_preview(database, project, scope)?;
    if !expanded_ids.is_empty() {
        let scope_pairs: Vec<(&str, &str)> = expanded_ids
            .iter()
            .map(|chat_id| (project, chat_id.as_str()))
            .collect();
        preview.artifacts = database
            .artifacts()
            .preview_reclaimable_for_chats(&scope_pairs)?;
    }
    Ok(preview)
}

/// Previews reclaimable storage across all projects matching `scope`, evaluating
/// shared media blobs and artifact payloads across the combined multi-project
/// scope so blobs shared exclusively among eligible projects are counted as
/// reclaimable instead of double-counted as retained (#1431).
pub fn preview_cleanup_across_projects(
    database: &Database,
    scope: CleanupScope,
) -> AppResult<Vec<CleanupPreview>> {
    let projects = stale_projects(database, scope)?;
    let mut collected: Vec<(CleanupPreview, Vec<String>)> = Vec::with_capacity(projects.len());
    for project in projects {
        collected.push(collect_project_preview(database, &project, scope)?);
    }
    let scope_pairs: Vec<(&str, &str)> = collected
        .iter()
        .flat_map(|(preview, ids)| {
            ids.iter()
                .map(move |chat_id| (preview.project_id.as_str(), chat_id.as_str()))
        })
        .collect();
    if !scope_pairs.is_empty() {
        let combined = database
            .artifacts()
            .preview_reclaimable_for_chats(&scope_pairs)?;
        if let Some((first, _)) = collected.iter_mut().find(|(_, ids)| !ids.is_empty()) {
            first.artifacts = combined;
        }
    }
    Ok(collected.into_iter().map(|(preview, _)| preview).collect())
}

fn collect_project_preview(
    database: &Database,
    project: &str,
    scope: CleanupScope,
) -> AppResult<(CleanupPreview, Vec<String>)> {
    validate_chat_identifier("Project ID", project)?;
    let connection = database.read_connection();
    let mut preview = CleanupPreview {
        project_id: project.to_owned(),
        scope: Some(scope),
        sqlite_shrink_guaranteed: false,
        ..CleanupPreview::default()
    };

    let (eligible_ids, pages_scanned) =
        collect_eligible_chats(&connection, project, scope, &mut preview)?;
    preview.pages_scanned = pages_scanned;
    if eligible_ids.is_empty() {
        return Ok((preview, Vec::new()));
    }

    // Include delegated descendants that purge_chats cascades alongside eligible parents.
    let expanded_ids = expand_delegated_descendants(&connection, project, &eligible_ids)?;
    preview.eligible_chats = expanded_ids.len() as u64;
    preview.eligible_roots = count_roots(&connection, project, &expanded_ids)?;

    accumulate_logical_usage(&connection, project, &expanded_ids, &mut preview)?;
    accumulate_prompt_images(database, &connection, project, &expanded_ids, &mut preview)?;
    Ok((preview, expanded_ids))
}

struct CandidateRow {
    id: String,
    matches_scope: bool,
    is_active: bool,
    is_pinned: bool,
    is_dirty_or_linked: bool,
}

fn collect_eligible_chats(
    connection: &Connection,
    project: &str,
    scope: CleanupScope,
    preview: &mut CleanupPreview,
) -> AppResult<(Vec<String>, usize)> {
    let cond = scope_condition(scope);
    let sql = format!(
        "SELECT
           c.id,
           ({cond}) AS matches_scope,
           (EXISTS(SELECT 1 FROM turns u WHERE u.project_id = c.project_id AND u.chat_id = c.id AND u.terminal_at IS NULL)
            OR EXISTS(SELECT 1 FROM session_runtime_epochs e WHERE e.project_id = c.project_id AND e.chat_id = c.id AND e.state IN ('starting','running','terminating'))
            OR EXISTS(SELECT 1 FROM delegated_subthreads d WHERE d.project_id = c.project_id AND (d.parent_chat_id = c.id OR d.root_chat_id = c.id) AND d.lifecycle IN ('queued','starting','running','waiting'))
           ) AS is_active,
           EXISTS(SELECT 1 FROM workbench_tabs w WHERE w.project_id = c.project_id AND w.id = c.id AND w.pinned = 1) AS is_pinned,
           (EXISTS(SELECT 1 FROM chat_queued_prompts q WHERE q.project_id = c.project_id AND q.chat_id = c.id)
            OR EXISTS(SELECT 1 FROM workbench_tabs w WHERE w.project_id = c.project_id AND w.id = c.id AND w.dirty = 1)
            OR EXISTS(SELECT 1 FROM workbench_tabs w WHERE w.project_id = c.project_id AND w.kind = 'chat' AND json_extract(w.metadata_json, '$.parentChatId') = c.id)
           ) AS is_dirty_or_linked
         FROM chats c
         WHERE c.project_id = ?1 AND c.id > ?2
         ORDER BY c.id ASC
         LIMIT ?3"
    );

    let mut cursor = String::new();
    let mut pages = 0usize;
    let mut candidates: Vec<String> = Vec::new();
    loop {
        let rows: Vec<CandidateRow> =
            connection.rows(&sql, params![project, cursor, PREVIEW_PAGE], |row| {
                Ok(CandidateRow {
                    id: row.get(0)?,
                    matches_scope: row.get(1)?,
                    is_active: row.get(2)?,
                    is_pinned: row.get(3)?,
                    is_dirty_or_linked: row.get(4)?,
                })
            })?;
        if rows.is_empty() {
            break;
        }
        pages = pages.saturating_add(1);
        let fetched = rows.len();
        if let Some(last) = rows.last() {
            cursor.clone_from(&last.id);
        }
        for row in rows {
            if !row.matches_scope {
                if scope != CleanupScope::Archived {
                    if row.is_pinned {
                        preview.skipped_pinned = preview.skipped_pinned.saturating_add(1);
                    } else if row.is_active {
                        preview.skipped_active = preview.skipped_active.saturating_add(1);
                    }
                }
                continue;
            }
            if row.is_active {
                preview.skipped_active = preview.skipped_active.saturating_add(1);
                continue;
            }
            if scope != CleanupScope::Project && row.is_pinned {
                preview.skipped_pinned = preview.skipped_pinned.saturating_add(1);
                continue;
            }
            if scope != CleanupScope::Project && row.is_dirty_or_linked {
                preview.skipped_dirty_or_linked = preview.skipped_dirty_or_linked.saturating_add(1);
                continue;
            }
            candidates.push(row.id);
        }
        if (fetched as i64) < PREVIEW_PAGE {
            break;
        }
    }

    if candidates.is_empty() {
        return Ok((candidates, pages));
    }

    // Peel fork leaves iteratively: any parent whose fork child is NOT in the
    // deletable set cannot be deleted until its fork children are deleted first.
    let mut deletable: HashSet<String> = candidates.iter().cloned().collect();
    let edges: Vec<(String, String)> = connection.rows(
        "SELECT parent_chat_id, child_chat_id
         FROM chat_lineage
         WHERE parent_project_id = ?1",
        [project],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let mut children_by_parent: HashMap<String, Vec<String>> = HashMap::new();
    for (parent, child) in edges {
        children_by_parent.entry(parent).or_default().push(child);
    }
    loop {
        let blocked: Vec<String> = deletable
            .iter()
            .filter(|parent| {
                children_by_parent
                    .get(*parent)
                    .is_some_and(|children| children.iter().any(|c| !deletable.contains(c)))
            })
            .cloned()
            .collect();
        if blocked.is_empty() {
            break;
        }
        for id in blocked {
            deletable.remove(&id);
            preview.skipped_fork_parents = preview.skipped_fork_parents.saturating_add(1);
        }
    }

    candidates.retain(|id| deletable.contains(id));
    Ok((candidates, pages))
}

fn expand_delegated_descendants(
    connection: &Connection,
    project: &str,
    seeds: &[String],
) -> AppResult<Vec<String>> {
    let mut seen: HashSet<String> = seeds.iter().cloned().collect();
    let mut out: Vec<String> = seeds.to_vec();
    for chunk in seeds.chunks(PREVIEW_PAGE as usize) {
        let ids_json = serde_json::json!(chunk).to_string();
        let descendants: Vec<String> = connection.values(
            "SELECT DISTINCT child_chat_id FROM delegated_subthreads
             WHERE project_id = ?1
               AND (parent_chat_id IN (SELECT value FROM json_each(?2))
                 OR root_chat_id IN (SELECT value FROM json_each(?2)))",
            params![project, ids_json],
        )?;
        for child in descendants {
            if seen.insert(child.clone()) {
                out.push(child);
            }
        }
    }
    out.sort();
    Ok(out)
}

fn count_roots(connection: &Connection, project: &str, chat_ids: &[String]) -> AppResult<u64> {
    let mut roots = 0u64;
    for chunk in chat_ids.chunks(PREVIEW_PAGE as usize) {
        let ids_json = serde_json::json!(chunk).to_string();
        let count: i64 = connection.one(
            "SELECT COUNT(*) FROM chats c
             WHERE c.project_id = ?1
               AND c.id IN (SELECT value FROM json_each(?2))
               AND NOT EXISTS(SELECT 1 FROM delegated_subthreads d WHERE d.child_chat_id = c.id)",
            params![project, ids_json],
            |row| row.get(0),
        )?;
        roots = roots.saturating_add(non_neg(count));
    }
    Ok(roots)
}

fn accumulate_logical_usage(
    connection: &Connection,
    project: &str,
    chat_ids: &[String],
    preview: &mut CleanupPreview,
) -> AppResult<()> {
    for chunk in chat_ids.chunks(PREVIEW_PAGE as usize) {
        let ids_json = serde_json::json!(chunk).to_string();
        let sums: [i64; 7] = connection.one(
            "SELECT COUNT(*),
                    COALESCE(SUM(turn_count), 0),
                    COALESCE(SUM(item_count), 0),
                    COALESCE(SUM(item_bytes), 0),
                    COALESCE(SUM(fact_count), 0),
                    COALESCE(SUM(fact_bytes), 0),
                    COALESCE(SUM(payload_bytes), 0)
             FROM acp_session_usage
             WHERE project_id = ?1
               AND chat_id IN (SELECT value FROM json_each(?2))",
            params![project, ids_json],
            |row| {
                Ok([
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ])
            },
        )?;
        preview.sessions_freed = preview.sessions_freed.saturating_add(non_neg(sums[0]));
        preview.turns_freed = preview.turns_freed.saturating_add(non_neg(sums[1]));
        preview.items_freed = preview.items_freed.saturating_add(non_neg(sums[2]));
        preview.item_bytes_freed = preview.item_bytes_freed.saturating_add(non_neg(sums[3]));
        preview.facts_freed = preview.facts_freed.saturating_add(non_neg(sums[4]));
        preview.fact_bytes_freed = preview.fact_bytes_freed.saturating_add(non_neg(sums[5]));
        preview.payload_bytes_freed = preview.payload_bytes_freed.saturating_add(non_neg(sums[6]));

        let child_bytes: i64 = connection.one(
            "SELECT COALESCE(SUM(COALESCE(m.logical_bytes, t.snapshot_bytes)), 0)
             FROM acp_child_thread_transcripts t
             LEFT JOIN acp_child_thread_meta m
               ON m.native_child_thread_id = t.native_child_thread_id
             WHERE t.project_id = ?1
               AND t.chat_id IN (SELECT value FROM json_each(?2))",
            params![project, ids_json],
            |row| row.get(0),
        )?;
        preview.child_snapshot_bytes_freed = preview
            .child_snapshot_bytes_freed
            .saturating_add(non_neg(child_bytes));
    }
    Ok(())
}

fn accumulate_prompt_images(
    database: &Database,
    connection: &Connection,
    project: &str,
    chat_ids: &[String],
    preview: &mut CleanupPreview,
) -> AppResult<()> {
    let image_root = database.image_artifact_root().ok();
    let mut seen_ids: HashSet<String> = HashSet::new();
    for chunk in chat_ids.chunks(PREVIEW_PAGE as usize) {
        let ids_json = serde_json::json!(chunk).to_string();
        let rows: Vec<(String, i64, i64)> = connection.rows(
            "SELECT id, full_bytes, thumbnail_bytes
             FROM chat_image_artifacts
             WHERE project_id = ?1
               AND chat_id IN (SELECT value FROM json_each(?2))",
            params![project, ids_json],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        for (id, full_bytes, thumb_bytes) in rows {
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            preview.prompt_image_files = preview.prompt_image_files.saturating_add(1);
            let measured = image_root
                .and_then(|root| measure_prompt_image_on_disk(root, &id))
                .unwrap_or_else(|| non_neg(full_bytes).saturating_add(non_neg(thumb_bytes)));
            preview.prompt_image_bytes = preview.prompt_image_bytes.saturating_add(measured);
        }
    }
    Ok(())
}

fn measure_prompt_image_on_disk(root: &std::path::Path, id: &str) -> Option<u64> {
    if !uuid::Uuid::parse_str(id).is_ok_and(|u| u.to_string() == id) {
        return None;
    }
    if reject_path_alias(root).is_err() {
        return None;
    }
    let mut total = 0u64;
    let mut found = false;
    for ext in ["full", "thumb"] {
        let path = root.join(format!("{id}.{ext}"));
        if reject_path_alias(&path).is_ok()
            && let Ok(meta) = fs::symlink_metadata(&path)
            && !meta.file_type().is_symlink()
            && meta.is_file()
        {
            total = total.saturating_add(meta.len());
            found = true;
        }
    }
    found.then_some(total)
}

fn non_neg(value: i64) -> u64 {
    u64::try_from(value.max(0)).unwrap_or(0)
}
