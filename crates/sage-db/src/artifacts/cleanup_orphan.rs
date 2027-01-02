//! Crash-recovery orphan reconciliation across `artifacts.db`, blobs, and mirror dirs (#1431).

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    sync::Mutex,
};

use rusqlite::{Connection, TransactionBehavior};
use sage_core::artifacts::MAX_SEGMENT_BYTES;
use sage_core::error::{AppError, AppResult};
use sage_core::files::reject_path_alias;

use crate::error::SqliteResultExt;
use crate::query::Query;

use super::blobs::{manifest_blob_key, validate_blob_filename};
use super::cleanup::purge_chats;
use super::types::validate_path_segment;

/// Summary of crash-recovery orphan cleanup across `artifacts.db`, mirrors, and blobs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrphanReconcileReport {
    pub purged_chats: usize,
    pub purged_artifacts: usize,
    pub removed_orphan_payloads: usize,
    pub removed_orphan_blobs: usize,
    pub removed_orphan_mirror_dirs: usize,
}

pub(super) fn reconcile_orphans(
    connection: &mut Connection,
    files_root: Option<&Path>,
    in_memory: &Mutex<HashMap<String, Vec<u8>>>,
    is_live_chat: impl Fn(&str, &str) -> bool,
) -> AppResult<OrphanReconcileReport> {
    let mut report = OrphanReconcileReport::default();
    let stored_chats: Vec<(String, String)> = connection.rows(
        "SELECT DISTINCT project_id, chat_id FROM chat_artifacts",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let stale_chats: Vec<(String, String)> = stored_chats
        .into_iter()
        .filter(|(project_id, chat_id)| !is_live_chat(project_id, chat_id))
        .collect();
    report.purged_chats = stale_chats.len();
    if !stale_chats.is_empty() {
        let borrowed: Vec<(&str, &str)> = stale_chats
            .iter()
            .map(|(p, c)| (p.as_str(), c.as_str()))
            .collect();
        report.purged_artifacts = purge_chats(connection, files_root, in_memory, &borrowed)?;
    }

    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .db()?;
    report.removed_orphan_payloads = tx.run(
        "DELETE FROM artifact_payloads
         WHERE NOT EXISTS (
           SELECT 1 FROM artifact_versions v WHERE v.payload_id = artifact_payloads.id
         )",
        [],
    )?;
    tx.commit().db()?;

    let referenced_blobs = collect_all_referenced_blobs(connection)?;
    report.removed_orphan_blobs = sweep_orphan_blobs(files_root, in_memory, &referenced_blobs)?;

    if let Some(root) = files_root {
        report.removed_orphan_mirror_dirs = sweep_orphan_mirror_dirs(root, &is_live_chat)?;
    }
    Ok(report)
}

fn collect_all_referenced_blobs(connection: &Connection) -> AppResult<HashSet<String>> {
    let bodies: Vec<String> = connection.values(
        "SELECT DISTINCT COALESCE(p.content, v.content)
         FROM artifact_versions v
         LEFT JOIN artifact_payloads p ON p.id = v.payload_id
         WHERE COALESCE(p.content, v.content) LIKE '%\"sageMedia\"%'",
        [],
    )?;
    let mut keys = HashSet::new();
    for body in bodies {
        if let Some((sha, ext)) = manifest_blob_key(&body) {
            keys.insert(format!("{sha}.{ext}"));
        }
    }
    Ok(keys)
}

fn sweep_orphan_blobs(
    files_root: Option<&Path>,
    in_memory: &Mutex<HashMap<String, Vec<u8>>>,
    referenced: &HashSet<String>,
) -> AppResult<usize> {
    let mut removed = 0usize;
    if let Some(root) = files_root {
        reject_path_alias(root)?;
        let dir = root.join("blobs");
        reject_path_alias(&dir)?;
        if !dir.is_dir() {
            return Ok(0);
        }
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if validate_blob_filename(&name).is_none() || referenced.contains(&name) {
                continue;
            }
            let target = entry.path();
            if reject_path_alias(&target).is_ok()
                && fs::symlink_metadata(&target).is_ok_and(|m| m.is_file())
                && fs::remove_file(&target).is_ok()
            {
                removed = removed.saturating_add(1);
            }
        }
        return Ok(removed);
    }
    let mut map = in_memory
        .lock()
        .map_err(|_| AppError::InvalidRequest("blob lock poisoned".into()))?;
    let before = map.len();
    map.retain(|name, _| referenced.contains(name));
    Ok(before.saturating_sub(map.len()))
}

fn sweep_orphan_mirror_dirs(
    root: &Path,
    is_live_chat: &impl Fn(&str, &str) -> bool,
) -> AppResult<usize> {
    reject_path_alias(root)?;
    if !root.is_dir() {
        return Ok(0);
    }
    let mut removed = 0usize;
    for proj_entry in fs::read_dir(root)? {
        let proj_entry = proj_entry?;
        let Some(project_id) = proj_entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if project_id == "blobs"
            || validate_path_segment("project_id", &project_id, MAX_SEGMENT_BYTES).is_err()
        {
            continue;
        }
        let proj_path = proj_entry.path();
        if reject_path_alias(&proj_path).is_err()
            || !fs::symlink_metadata(&proj_path).is_ok_and(|m| m.is_dir())
        {
            continue;
        }
        for chat_entry in fs::read_dir(&proj_path)? {
            let chat_entry = chat_entry?;
            let Some(chat_id) = chat_entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if validate_path_segment("chat_id", &chat_id, MAX_SEGMENT_BYTES).is_err()
                || is_live_chat(&project_id, &chat_id)
            {
                continue;
            }
            let chat_path = chat_entry.path();
            if reject_path_alias(&chat_path).is_ok()
                && fs::symlink_metadata(&chat_path).is_ok_and(|m| m.is_dir())
                && fs::remove_dir_all(&chat_path).is_ok()
            {
                removed = removed.saturating_add(1);
            }
        }
    }
    Ok(removed)
}
