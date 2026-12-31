//! Phase 1 fast SQLite storage headroom and limiting-quota analysis (#1425).
//!
//! Runs strictly read-only queries against `Database::read_connection()` and
//! `Database::physical_snapshot()` plus single-file `stat` calls for sidecar
//! SQLite databases so Data settings paints exact quota headroom immediately
//! without blocking on recursive directory walks.

mod quotas;

use std::{collections::HashMap, fs, path::Path};

use sage_acp_store::ThreadSummaryScope;
use sage_core::{error::AppResult, limits::LIMITS};
use sage_db::{database::Database, physical_storage::PhysicalDbSnapshot, query::Query};

use crate::chat_rows::{ProjectChatCounts, chat_counts_by_project_in};

use self::quotas::{GlobalUsageTotals, build_meters, select_limiting_quota};
pub use self::quotas::{QuotaDimension, QuotaMeter, QuotaSeverity};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SqliteStoreSize {
    pub main_bytes: u64,
    pub wal_bytes: u64,
    pub shm_bytes: u64,
}

impl SqliteStoreSize {
    pub fn total_bytes(self) -> u64 {
        self.main_bytes
            .saturating_add(self.wal_bytes)
            .saturating_add(self.shm_bytes)
    }

    fn measure(path: &Path) -> Self {
        let stat = |candidate: &Path| {
            fs::symlink_metadata(candidate)
                .ok()
                .filter(|m| m.is_file())
                .map_or(0, |m| m.len())
        };
        let sidecar = |suffix: &str| {
            let Some(name) = path.file_name() else {
                return 0;
            };
            let mut os = name.to_os_string();
            os.push(suffix);
            stat(&path.with_file_name(os))
        };
        Self {
            main_bytes: stat(path),
            wal_bytes: sidecar("-wal"),
            shm_bytes: sidecar("-shm"),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SidecarDbSizes {
    pub settings_db: SqliteStoreSize,
    pub chat_search_db: SqliteStoreSize,
    pub artifacts_db: SqliteStoreSize,
    pub provider_usage_db: SqliteStoreSize,
    pub browsing_history_db: SqliteStoreSize,
    pub browser_credentials_db: SqliteStoreSize,
    pub pinned_apps_db: SqliteStoreSize,
}

impl SidecarDbSizes {
    pub fn total_bytes(self) -> u64 {
        self.settings_db
            .total_bytes()
            .saturating_add(self.chat_search_db.total_bytes())
            .saturating_add(self.artifacts_db.total_bytes())
            .saturating_add(self.provider_usage_db.total_bytes())
            .saturating_add(self.browsing_history_db.total_bytes())
            .saturating_add(self.browser_credentials_db.total_bytes())
            .saturating_add(self.pinned_apps_db.total_bytes())
    }

    fn measure(profile_dir: &Path) -> Self {
        Self {
            settings_db: SqliteStoreSize::measure(&profile_dir.join("settings.db")),
            chat_search_db: SqliteStoreSize::measure(&profile_dir.join("chat-search.db")),
            artifacts_db: SqliteStoreSize::measure(&profile_dir.join("artifacts.db")),
            provider_usage_db: SqliteStoreSize::measure(&profile_dir.join("provider-usage.db")),
            browsing_history_db: SqliteStoreSize::measure(&profile_dir.join("browsing-history.db")),
            browser_credentials_db: SqliteStoreSize::measure(
                &profile_dir.join("browser-credentials.db"),
            ),
            pinned_apps_db: SqliteStoreSize::measure(
                &profile_dir.join(crate::PINNED_APPS_FILE_NAME),
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectStorageHeadroom {
    pub project_id: String,
    pub project_name: String,
    pub is_internal: bool,
    pub active_roots: u64,
    pub archived_roots: u64,
    pub active_chats: u64,
    pub archived_chats: u64,
    pub total_chats: u64,
    pub chat_limit: u64,
    pub sessions: u64,
    pub session_limit: u64,
    pub turns: u64,
    pub turn_limit: u64,
    pub items: u64,
    pub facts: u64,
    pub logical_payload_bytes: u64,
    pub child_snapshot_bytes: u64,
    pub prompt_image_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageHeadroomSnapshot {
    pub write_generation: u64,
    pub active_roots: u64,
    pub archived_roots: u64,
    pub active_chats: u64,
    pub archived_chats: u64,
    pub total_chats: u64,
    pub chats_limit: u64,
    pub sessions: u64,
    pub sessions_limit: u64,
    pub turns: u64,
    pub turns_limit: u64,
    pub items: u64,
    pub items_limit: u64,
    pub item_bytes: u64,
    pub item_bytes_limit: u64,
    pub facts: u64,
    pub facts_limit: u64,
    pub fact_bytes: u64,
    pub fact_bytes_limit: u64,
    pub shared_payload_bytes: u64,
    pub shared_payload_bytes_limit: u64,
    pub child_snapshot_bytes: u64,
    pub prompt_image_count: u64,
    pub prompt_image_bytes: u64,
    pub physical: PhysicalDbSnapshot,
    pub sidecar_dbs: SidecarDbSizes,
    pub projects: Vec<ProjectStorageHeadroom>,
    pub meters: Vec<QuotaMeter>,
    pub limiting_quota: QuotaMeter,
}

impl StorageHeadroomSnapshot {
    pub fn is_stale_for(&self, database: &Database) -> bool {
        self.write_generation != database.write_generation()
    }

    pub fn guidance_message(&self) -> &'static str {
        match self.limiting_quota.dimension {
            QuotaDimension::ProjectChats | QuotaDimension::GlobalChats => {
                "Archiving keeps history and still counts toward chat limits; permanently deleting archived threads frees logical quota."
            }
            QuotaDimension::PhysicalMainDbBytes | QuotaDimension::PhysicalWalBytes => {
                "Deleting threads frees logical quota and returns SQLite pages to the freelist; disk space shrinks after compaction or checkpoint."
            }
            _ => {
                "Permanently deleting old threads frees logical history quota; SQLite returns freed pages to its freelist for reuse."
            }
        }
    }
}

/// Phase 1 fast read-only storage headroom snapshot covering logical quotas,
/// active vs archived Surface roots and stored chats, child snapshots,
/// SQLite physical pages/freelist/WAL, and sidecar DB sizes (#1425).
pub fn load_storage_headroom(database: &Database) -> AppResult<StorageHeadroomSnapshot> {
    let _ = crate::thread_summaries::count_thread_summaries(
        database,
        ThreadSummaryScope::Active,
        None,
    )?;
    let write_generation = database.write_generation();
    let physical = database.physical_snapshot()?;
    let sidecar_dbs = database
        .profile_directory()
        .ok()
        .map(SidecarDbSizes::measure)
        .unwrap_or_default();

    let connection = database.read_connection();
    let store_usage: [i64; 8] = connection.one(
        "SELECT chat_count, session_count, turn_count, item_count, item_bytes,
                fact_count, fact_bytes, shared_payload_bytes
         FROM acp_store_usage WHERE singleton = 1",
        [],
        |row| {
            Ok([
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
            ])
        },
    )?;

    let root_counts = load_root_counts(&connection)?;
    let chat_counts = chat_counts_by_project_in(&connection)?;
    let child_bytes = load_child_snapshot_bytes(&connection)?;
    let (prompt_image_count, prompt_image_bytes, image_bytes_by_project) =
        load_prompt_image_usage(&connection)?;
    let projects = load_project_headroom(
        &connection,
        &root_counts,
        &chat_counts,
        &child_bytes,
        &image_bytes_by_project,
    )?;

    let active_roots: u64 = root_counts.values().map(|(a, _)| *a).sum();
    let archived_roots: u64 = root_counts.values().map(|(_, r)| *r).sum();
    let active_chats: u64 = chat_counts.values().map(|c| c.active_chats).sum();
    let archived_chats: u64 = chat_counts.values().map(|c| c.archived_chats).sum();
    let child_snapshot_bytes: u64 = child_bytes.values().copied().sum();

    let totals = GlobalUsageTotals {
        total_chats: non_neg(store_usage[0]).max(active_chats.saturating_add(archived_chats)),
        sessions: non_neg(store_usage[1]),
        turns: non_neg(store_usage[2]),
        items: non_neg(store_usage[3]),
        item_bytes: non_neg(store_usage[4]),
        facts: non_neg(store_usage[5]),
        fact_bytes: non_neg(store_usage[6]),
        shared_payload_bytes: non_neg(store_usage[7]),
    };
    let meters = build_meters(&projects, &totals, physical);
    let limiting_quota = select_limiting_quota(&meters);
    let limits = &LIMITS.durable;

    Ok(StorageHeadroomSnapshot {
        write_generation,
        active_roots,
        archived_roots,
        active_chats,
        archived_chats,
        total_chats: totals.total_chats,
        chats_limit: limits.chats_global,
        sessions: totals.sessions,
        sessions_limit: limits.sessions_global,
        turns: totals.turns,
        turns_limit: limits.turns_global,
        items: totals.items,
        items_limit: limits.items_global,
        item_bytes: totals.item_bytes,
        item_bytes_limit: limits.item_bytes_global,
        facts: totals.facts,
        facts_limit: limits.facts_global,
        fact_bytes: totals.fact_bytes,
        fact_bytes_limit: limits.fact_bytes_global,
        shared_payload_bytes: totals.shared_payload_bytes,
        shared_payload_bytes_limit: limits.shared_payload_bytes_global,
        child_snapshot_bytes,
        prompt_image_count,
        prompt_image_bytes,
        physical,
        sidecar_dbs,
        projects,
        meters,
        limiting_quota,
    })
}

fn load_root_counts(connection: &rusqlite::Connection) -> AppResult<HashMap<String, (u64, u64)>> {
    let rows = connection.rows(
        "SELECT project_id,
                SUM(CASE WHEN is_archived = 0 THEN 1 ELSE 0 END),
                SUM(CASE WHEN is_archived = 1 THEN 1 ELSE 0 END)
         FROM thread_summaries
         WHERE is_root = 1
         GROUP BY project_id",
        [],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                (non_neg(row.get(1)?), non_neg(row.get(2)?)),
            ))
        },
    )?;
    Ok(rows.into_iter().collect())
}

fn load_child_snapshot_bytes(connection: &rusqlite::Connection) -> AppResult<HashMap<String, u64>> {
    let rows = connection.rows(
        "SELECT t.project_id,
                COALESCE(SUM(COALESCE(m.logical_bytes, t.snapshot_bytes)), 0)
         FROM acp_child_thread_transcripts t
         LEFT JOIN acp_child_thread_meta m
           ON m.native_child_thread_id = t.native_child_thread_id
         GROUP BY t.project_id",
        [],
        |row| Ok((row.get::<_, String>(0)?, non_neg(row.get(1)?))),
    )?;
    Ok(rows.into_iter().collect())
}

type PromptImageUsage = (u64, u64, HashMap<String, u64>);

fn load_prompt_image_usage(connection: &rusqlite::Connection) -> AppResult<PromptImageUsage> {
    let rows = connection.rows(
        "SELECT project_id, COUNT(*), COALESCE(SUM(full_bytes + thumbnail_bytes), 0)
         FROM chat_image_artifacts
         GROUP BY project_id",
        [],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                non_neg(row.get(1)?),
                non_neg(row.get(2)?),
            ))
        },
    )?;
    let mut total_count = 0u64;
    let mut total_bytes = 0u64;
    let mut by_project = HashMap::with_capacity(rows.len());
    for (project_id, count, bytes) in rows {
        total_count = total_count.saturating_add(count);
        total_bytes = total_bytes.saturating_add(bytes);
        by_project.insert(project_id, bytes);
    }
    Ok((total_count, total_bytes, by_project))
}

fn load_project_headroom(
    connection: &rusqlite::Connection,
    root_counts: &HashMap<String, (u64, u64)>,
    chat_counts: &HashMap<String, ProjectChatCounts>,
    child_bytes: &HashMap<String, u64>,
    image_bytes: &HashMap<String, u64>,
) -> AppResult<Vec<ProjectStorageHeadroom>> {
    let limits = &LIMITS.durable;
    let rows = connection.rows(
        "SELECT p.id, p.name, p.kind,
                COALESCE(u.chat_count, 0), COALESCE(u.session_count, 0),
                COALESCE(u.turn_count, 0), COALESCE(u.item_count, 0),
                COALESCE(u.fact_count, 0), COALESCE(u.payload_bytes, 0)
         FROM projects p
         LEFT JOIN acp_project_usage u ON u.project_id = p.id
         ORDER BY COALESCE(u.chat_count, 0) DESC, p.created_at DESC, p.id ASC",
        [],
        |row| {
            let project_id: String = row.get(0)?;
            let project_name: String = row.get(1)?;
            let kind: String = row.get(2)?;
            let ledger_chats = non_neg(row.get(3)?);
            let sessions = non_neg(row.get(4)?);
            let turns = non_neg(row.get(5)?);
            let items = non_neg(row.get(6)?);
            let facts = non_neg(row.get(7)?);
            let logical_payload_bytes = non_neg(row.get(8)?);
            let (active_roots, archived_roots) =
                root_counts.get(&project_id).copied().unwrap_or((0, 0));
            let counts = chat_counts.get(&project_id).copied().unwrap_or_default();
            let total_chats = ledger_chats.max(counts.total());
            Ok(ProjectStorageHeadroom {
                is_internal: kind != "user",
                active_roots,
                archived_roots,
                active_chats: counts.active_chats,
                archived_chats: counts.archived_chats,
                total_chats,
                chat_limit: limits.chats_per_project,
                sessions,
                session_limit: limits.sessions_per_project,
                turns,
                turn_limit: limits.turns_per_project,
                items,
                facts,
                logical_payload_bytes,
                child_snapshot_bytes: child_bytes.get(&project_id).copied().unwrap_or(0),
                prompt_image_bytes: image_bytes.get(&project_id).copied().unwrap_or(0),
                project_id,
                project_name,
            })
        },
    )?;
    Ok(rows)
}

fn non_neg(value: i64) -> u64 {
    u64::try_from(value.max(0)).unwrap_or(0)
}
