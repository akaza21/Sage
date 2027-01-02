//! Read-only shared-blob reclaimable preview and batched multi-chat purge (#1431).

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    sync::Mutex,
};

use rusqlite::{Connection, TransactionBehavior, params};
use sage_core::artifacts::MAX_SEGMENT_BYTES;
use sage_core::error::{AppError, AppResult};
use sage_core::files::reject_path_alias;

use crate::error::SqliteResultExt;
use crate::query::Query;

use super::blobs::{manifest_blob_key, prune_unreferenced_blobs};
use super::schema::remove_chat_mirror_dir;
use super::types::validate_path_segment;

const PURGE_BATCH_SIZE: usize = 256;

/// Read-only storage reclamation estimate across a multi-chat cleanup scope without
/// double-counting shared payloads or Tier 3 media blobs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArtifactCleanupPreview {
    pub artifact_count: usize,
    pub version_count: usize,
    pub annotation_count: usize,
    pub reclaimable_payload_bytes: u64,
    pub reclaimable_mirror_bytes: u64,
    pub reclaimable_blob_count: usize,
    pub reclaimable_blob_bytes: u64,
    pub shared_retained_blob_count: usize,
}

pub(super) fn preview_reclaimable_for_chats(
    connection: &Connection,
    files_root: Option<&Path>,
    in_memory: &Mutex<HashMap<String, Vec<u8>>>,
    chats: &[(&str, &str)],
) -> AppResult<ArtifactCleanupPreview> {
    let (scope, unique) = dedupe_valid_chats(chats)?;
    if unique.is_empty() {
        return Ok(ArtifactCleanupPreview::default());
    }

    let mut preview = ArtifactCleanupPreview::default();
    let mut payload_refs_in_scope: HashMap<i64, (usize, u64)> = HashMap::new();
    let mut scope_blobs: HashSet<(String, String)> = HashSet::new();

    for chunk in unique.chunks(PURGE_BATCH_SIZE) {
        for &(project_id, chat_id) in chunk {
            accumulate_chat_preview(
                connection,
                files_root,
                project_id,
                chat_id,
                &mut preview,
                &mut payload_refs_in_scope,
                &mut scope_blobs,
            )?;
        }
    }

    for (payload_id, (in_scope_refs, byte_len)) in payload_refs_in_scope {
        let total_refs: i64 = connection.one(
            "SELECT COUNT(*) FROM artifact_versions WHERE payload_id = ?1",
            params![payload_id],
            |row| row.get(0),
        )?;
        if usize::try_from(total_refs.max(0)).unwrap_or(0) <= in_scope_refs {
            preview.reclaimable_payload_bytes =
                preview.reclaimable_payload_bytes.saturating_add(byte_len);
        }
    }

    for (sha256, ext) in scope_blobs {
        let pattern = format!("%\"{sha256}\"%");
        let refs = connection.rows(
            "SELECT v.project_id, v.chat_id, COALESCE(p.content, v.content)
             FROM artifact_versions v
             LEFT JOIN artifact_payloads p ON p.id = v.payload_id
             WHERE COALESCE(p.content, v.content) LIKE ?1",
            params![pattern],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )?;
        let shared_outside = refs.iter().any(|(p, c, body)| {
            !scope.contains(&(p.clone(), c.clone()))
                && manifest_blob_key(body).is_some_and(|(s, e)| s == sha256 && e == ext)
        });
        if shared_outside {
            preview.shared_retained_blob_count =
                preview.shared_retained_blob_count.saturating_add(1);
        } else {
            preview.reclaimable_blob_count = preview.reclaimable_blob_count.saturating_add(1);
            let bytes = measure_blob_bytes(files_root, in_memory, &sha256, &ext)?;
            preview.reclaimable_blob_bytes = preview.reclaimable_blob_bytes.saturating_add(bytes);
        }
    }

    Ok(preview)
}

pub(super) fn purge_chats(
    connection: &mut Connection,
    files_root: Option<&Path>,
    in_memory: &Mutex<HashMap<String, Vec<u8>>>,
    chats: &[(&str, &str)],
) -> AppResult<usize> {
    let (_, unique) = dedupe_valid_chats(chats)?;
    if unique.is_empty() {
        return Ok(0);
    }

    let mut total_deleted = 0usize;
    let mut candidate_blobs: HashSet<(String, String)> = HashSet::new();
    for chunk in unique.chunks(PURGE_BATCH_SIZE) {
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .db()?;
        let mut candidate_payloads: HashSet<i64> = HashSet::new();
        for &(project_id, chat_id) in chunk {
            let pids: Vec<i64> = tx.values(
                "SELECT DISTINCT payload_id FROM artifact_versions
                 WHERE project_id = ?1 AND chat_id = ?2 AND payload_id IS NOT NULL",
                params![project_id, chat_id],
            )?;
            candidate_payloads.extend(pids);
            let media_bodies: Vec<String> = tx.values(
                "SELECT DISTINCT COALESCE(p.content, v.content)
                 FROM artifact_versions v
                 LEFT JOIN artifact_payloads p ON p.id = v.payload_id
                 WHERE v.project_id = ?1 AND v.chat_id = ?2
                   AND COALESCE(p.content, v.content) LIKE '%\"sageMedia\"%'",
                params![project_id, chat_id],
            )?;
            for body in media_bodies {
                if let Some(key) = manifest_blob_key(&body) {
                    candidate_blobs.insert(key);
                }
            }
            let deleted = tx.run(
                "DELETE FROM chat_artifacts WHERE project_id = ?1 AND chat_id = ?2",
                params![project_id, chat_id],
            )?;
            total_deleted = total_deleted.saturating_add(deleted);
        }
        for payload_id in candidate_payloads {
            tx.run(
                "DELETE FROM artifact_payloads
                 WHERE id = ?1
                   AND NOT EXISTS (SELECT 1 FROM artifact_versions WHERE payload_id = ?1)",
                params![payload_id],
            )?;
        }
        tx.commit().db()?;
    }

    let candidates: Vec<(String, String)> = candidate_blobs.into_iter().collect();
    prune_unreferenced_blobs(connection, files_root, in_memory, &candidates)?;
    if let Some(root) = files_root {
        for (project_id, chat_id) in unique {
            remove_chat_mirror_dir(root, project_id, chat_id)?;
        }
    }
    Ok(total_deleted)
}

type ChatScope<'a> = (HashSet<(String, String)>, Vec<(&'a str, &'a str)>);

fn dedupe_valid_chats<'a>(chats: &[(&'a str, &'a str)]) -> AppResult<ChatScope<'a>> {
    let mut scope: HashSet<(String, String)> = HashSet::with_capacity(chats.len());
    let mut unique: Vec<(&'a str, &'a str)> = Vec::with_capacity(chats.len());
    for &(project_id, chat_id) in chats {
        validate_path_segment("project_id", project_id, MAX_SEGMENT_BYTES)?;
        validate_path_segment("chat_id", chat_id, MAX_SEGMENT_BYTES)?;
        if scope.insert((project_id.to_owned(), chat_id.to_owned())) {
            unique.push((project_id, chat_id));
        }
    }
    Ok((scope, unique))
}

fn accumulate_chat_preview(
    connection: &Connection,
    files_root: Option<&Path>,
    project_id: &str,
    chat_id: &str,
    preview: &mut ArtifactCleanupPreview,
    payload_refs: &mut HashMap<i64, (usize, u64)>,
    scope_blobs: &mut HashSet<(String, String)>,
) -> AppResult<()> {
    let art_count: i64 = connection.one(
        "SELECT COUNT(*) FROM chat_artifacts WHERE project_id = ?1 AND chat_id = ?2",
        params![project_id, chat_id],
        |row| row.get(0),
    )?;
    let ver_count: i64 = connection.one(
        "SELECT COUNT(*) FROM artifact_versions WHERE project_id = ?1 AND chat_id = ?2",
        params![project_id, chat_id],
        |row| row.get(0),
    )?;
    let ann_count: i64 = connection.one(
        "SELECT COUNT(*) FROM artifact_annotations WHERE project_id = ?1 AND chat_id = ?2",
        params![project_id, chat_id],
        |row| row.get(0),
    )?;
    preview.artifact_count = preview
        .artifact_count
        .saturating_add(usize::try_from(art_count.max(0)).unwrap_or(0));
    preview.version_count = preview
        .version_count
        .saturating_add(usize::try_from(ver_count.max(0)).unwrap_or(0));
    preview.annotation_count = preview
        .annotation_count
        .saturating_add(usize::try_from(ann_count.max(0)).unwrap_or(0));

    let payload_rows = connection.rows(
        "SELECT v.payload_id, COALESCE(p.byte_len, 0),
                CASE WHEN v.payload_id IS NULL THEN LENGTH(CAST(v.content AS BLOB)) ELSE 0 END
         FROM artifact_versions v
         LEFT JOIN artifact_payloads p ON p.id = v.payload_id
         WHERE v.project_id = ?1 AND v.chat_id = ?2",
        params![project_id, chat_id],
        |row| {
            Ok((
                row.get::<_, Option<i64>>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        },
    )?;
    for (payload_id, byte_len, inline_len) in payload_rows {
        if let Some(pid) = payload_id {
            let entry = payload_refs
                .entry(pid)
                .or_insert((0, u64::try_from(byte_len.max(0)).unwrap_or(0)));
            entry.0 = entry.0.saturating_add(1);
        } else {
            preview.reclaimable_payload_bytes = preview
                .reclaimable_payload_bytes
                .saturating_add(u64::try_from(inline_len.max(0)).unwrap_or(0));
        }
    }

    let media_bodies: Vec<String> = connection.values(
        "SELECT DISTINCT COALESCE(p.content, v.content)
         FROM artifact_versions v
         LEFT JOIN artifact_payloads p ON p.id = v.payload_id
         WHERE v.project_id = ?1 AND v.chat_id = ?2
           AND COALESCE(p.content, v.content) LIKE '%\"sageMedia\"%'",
        params![project_id, chat_id],
    )?;
    for body in media_bodies {
        if let Some(key) = manifest_blob_key(&body) {
            scope_blobs.insert(key);
        }
    }

    if let Some(root) = files_root {
        preview.reclaimable_mirror_bytes = preview
            .reclaimable_mirror_bytes
            .saturating_add(measure_chat_mirror_bytes(root, project_id, chat_id)?);
    }
    Ok(())
}

fn measure_chat_mirror_bytes(root: &Path, project_id: &str, chat_id: &str) -> AppResult<u64> {
    reject_path_alias(root)?;
    let proj_dir = root.join(project_id);
    reject_path_alias(&proj_dir)?;
    let chat_dir = proj_dir.join(chat_id);
    reject_path_alias(&chat_dir)?;
    let Ok(entries) = fs::read_dir(&chat_dir) else {
        return Ok(0);
    };
    let mut total = 0u64;
    for entry in entries {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        if reject_path_alias(&path).is_err() {
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(&path)
            && meta.is_file()
        {
            total = total.saturating_add(meta.len());
        }
    }
    Ok(total)
}

fn measure_blob_bytes(
    files_root: Option<&Path>,
    in_memory: &Mutex<HashMap<String, Vec<u8>>>,
    sha256: &str,
    ext: &str,
) -> AppResult<u64> {
    let name = format!("{sha256}.{ext}");
    if let Some(root) = files_root {
        let dir = root.join("blobs");
        let target = dir.join(&name);
        if reject_path_alias(root).is_ok()
            && reject_path_alias(&dir).is_ok()
            && reject_path_alias(&target).is_ok()
            && let Ok(meta) = fs::symlink_metadata(&target)
            && meta.is_file()
        {
            return Ok(meta.len());
        }
        return Ok(0);
    }
    let map = in_memory
        .lock()
        .map_err(|_| AppError::InvalidRequest("blob lock poisoned".into()))?;
    Ok(map.get(&name).map_or(0, |b| b.len() as u64))
}
