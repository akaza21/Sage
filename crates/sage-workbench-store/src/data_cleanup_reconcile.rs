//! Crash-recoverable, idempotent sidecar orphan reconciliation across
//! `chat-search.db`, `artifacts.db`, mirror dirs, media blobs, prompt images,
//! and `settings.db` (`archived_thread_chats`, `pending_sidecar_purges`) (#1431).

use std::{collections::HashSet, fs};

use sage_core::error::AppResult;
use sage_core::files::reject_path_alias;
use sage_db::artifacts::OrphanReconcileReport;
use sage_db::database::Database;
use sage_db::query::Query;

use crate::chat::purge::remove_image_files;
use crate::settings_store::SettingsStore;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SidecarReconcileReport {
    pub replayed_journal_entries: usize,
    pub discarded_live_journal_entries: usize,
    pub deleted_search_items: usize,
    pub removed_orphan_image_files: usize,
    pub removed_archived_thread_rows: usize,
    pub artifacts: OrphanReconcileReport,
}

/// Replays any incomplete sidecar purge intents from `pending_sidecar_purges`
/// and reconciles orphaned artifacts, blobs, mirrors, prompt image files, and
/// archived-thread metadata against the live `chats` table in `sage.db`.
///
/// Safe and idempotent to run on startup or after an interrupted cleanup.
pub fn reconcile_purged_sidecars(
    database: &Database,
    settings: Option<&SettingsStore>,
) -> AppResult<SidecarReconcileReport> {
    let (live_chats, live_chat_ids, live_image_ids) = load_live_sets(database)?;
    let mut report = SidecarReconcileReport::default();

    if let Some(settings) = settings {
        let pending = settings.list_pending_sidecar_purges()?;
        let mut to_clear: Vec<(String, String)> = Vec::with_capacity(pending.len());
        let mut dead_chat_ids: Vec<String> = Vec::new();
        for entry in pending {
            if live_chats.contains(&(entry.project_id.clone(), entry.chat_id.clone())) {
                // Phase 2 never committed in `sage.db`; discard aborted intent without touching sidecars.
                report.discarded_live_journal_entries =
                    report.discarded_live_journal_entries.saturating_add(1);
                to_clear.push((entry.project_id, entry.chat_id));
                continue;
            }
            remove_image_files(database, &entry.image_ids);
            if let Ok(removed) = database
                .chat_search_index()
                .delete_chat(&entry.project_id, &entry.chat_id)
            {
                report.deleted_search_items = report.deleted_search_items.saturating_add(removed);
            }
            dead_chat_ids.push(entry.chat_id.clone());
            to_clear.push((entry.project_id, entry.chat_id));
            report.replayed_journal_entries = report.replayed_journal_entries.saturating_add(1);
        }
        if !dead_chat_ids.is_empty() {
            let borrowed: Vec<&str> = dead_chat_ids.iter().map(String::as_str).collect();
            let forgotten = settings.forget_archived_chats(&borrowed)?;
            report.removed_archived_thread_rows = report
                .removed_archived_thread_rows
                .saturating_add(forgotten);
        }
        if !to_clear.is_empty() {
            let pairs: Vec<(&str, &str)> = to_clear
                .iter()
                .map(|(p, c)| (p.as_str(), c.as_str()))
                .collect();
            settings.clear_pending_sidecar_purges(&pairs)?;
        }
        let swept = settings.retain_archived_threads_for_live_chats(&live_chat_ids)?;
        report.removed_archived_thread_rows =
            report.removed_archived_thread_rows.saturating_add(swept);
    }

    report.artifacts = database
        .artifacts()
        .reconcile_orphans(|project_id, chat_id| {
            live_chats.contains(&(project_id.to_owned(), chat_id.to_owned()))
        })?;

    report.removed_orphan_image_files = sweep_orphan_image_files(database, &live_image_ids);
    Ok(report)
}

type LiveSets = (HashSet<(String, String)>, HashSet<String>, HashSet<String>);

fn load_live_sets(database: &Database) -> AppResult<LiveSets> {
    let connection = database.read_connection();
    let chats = connection.rows("SELECT project_id, id FROM chats", [], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut live_chats = HashSet::with_capacity(chats.len());
    let mut live_chat_ids = HashSet::with_capacity(chats.len());
    for (project_id, chat_id) in chats {
        live_chat_ids.insert(chat_id.clone());
        live_chats.insert((project_id, chat_id));
    }
    let live_image_ids: HashSet<String> = connection
        .values::<String>("SELECT id FROM chat_image_artifacts", [])?
        .into_iter()
        .collect();
    Ok((live_chats, live_chat_ids, live_image_ids))
}

fn sweep_orphan_image_files(database: &Database, live_image_ids: &HashSet<String>) -> usize {
    let Ok(root) = database.image_artifact_root() else {
        return 0;
    };
    if reject_path_alias(root).is_err() || !root.is_dir() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Some((stem, ext)) = name.rsplit_once('.') else {
            continue;
        };
        if !matches!(ext, "full" | "thumb") {
            continue;
        }
        if !uuid::Uuid::parse_str(stem).is_ok_and(|uuid| uuid.to_string() == stem) {
            continue;
        }
        if live_image_ids.contains(stem) {
            continue;
        }
        let target = entry.path();
        if reject_path_alias(&target).is_ok()
            && fs::symlink_metadata(&target).is_ok_and(|meta| meta.is_file())
            && sage_images::remove_image_file(&target).is_ok()
        {
            removed = removed.saturating_add(1);
        }
    }
    removed
}
