use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{Arc, Mutex, atomic::Ordering},
    time::Duration,
};

use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_core::sync::lock;
use sage_db::columns::add_column;
use sage_db::database::{Database, ShutdownCheckpointReport};
use sage_db::error::SqliteResultExt;
use sage_db::query::Query;

pub(crate) mod agent_chat_split;
pub(crate) mod agent_panel_preferences;
pub(crate) mod agent_rail_view;
pub(crate) mod archived_threads;
pub(crate) mod artifact_preferences;
mod backup;
pub(crate) mod browser_preferences;
pub(crate) mod browser_tabs;
pub(crate) mod chat_access;
pub(crate) mod chat_access_draft;
pub(crate) mod chat_read_marks;
pub(crate) mod cleanup_journal;
mod codex_asking_modes;
pub(crate) mod cross_host_side_threads;
pub(crate) mod custom_acp_agents;
mod deleted_worktrees;
pub(crate) mod device_preferences;
mod draft_commands;
pub(crate) mod editor_open_tabs;
pub(crate) mod editor_settings;
mod harness_model_listings;
pub(crate) mod harness_overrides;
mod harness_update_check;
mod keyboard_shortcuts;
mod last_seen;
pub(crate) mod new_chat_defaults;
pub(crate) mod notifications;
mod onboarding;
mod project_editor_settings;
pub(crate) mod pull_requests;
pub(crate) mod read_pool;
pub(crate) mod remote_hosts;
pub(crate) mod remote_hosts_threads;
pub(crate) mod remote_hosts_types;
pub(crate) mod review_authorship;
pub(crate) mod review_snapshots;
pub(crate) mod right_pane_tabs;
pub(crate) mod saved_thread_views;
pub(crate) mod sidebar_enrichment;
mod single_row;
mod skipped_questions;
mod starred_models;
pub(crate) mod surface_preferences;
mod terminal_dock;
mod theme_colors;
mod title_preferences;
pub(crate) mod transcript_display;
mod tray_preferences;
mod turn_access;
pub(crate) mod ui_appearance;
pub(crate) mod unsent_work;
pub(crate) mod voice_preferences;
pub(crate) mod window_placement;
pub(crate) mod workbench_layout;

pub(crate) use chat_read_marks::{ChatReadMark, ChatReadMarkWrite};
pub(crate) use cleanup_journal::PendingSidecarPurge;
pub use read_pool::{DEFAULT_SETTINGS_READER_DRAIN_TIMEOUT, SettingsShutdownReport};
use read_pool::{
    READ_POOL_ACQUIRE_TIMEOUT, READ_POOL_SIZE, SettingsPoolState, SettingsReadConnection,
    SettingsReadPool,
};
use single_row::SingleRow;

const SETTINGS_SCHEMA_VERSION: i64 = 2;

const SENTINEL_TABLES: [&str; 6] = [
    "editor_settings",
    "workbench_layout",
    "unsent_work",
    "pending_sidecar_purges",
    "archived_thread_chats",
    "onboarding_state",
];

/// Coordinated shutdown report covering both `sage.db` (plus sidecars) and `settings.db` (#1443).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkbenchShutdownReport {
    pub database: ShutdownCheckpointReport,
    pub settings: SettingsShutdownReport,
}

/// Drains pooled readers and runs coalesced WAL truncation + clean close across
/// `sage.db`, `chat-search.db`, `provider-usage.db`, `artifacts.db`, and `settings.db` (#1443).
pub fn checkpoint_and_close_workbench_within(
    database: &Database,
    settings: &SettingsStore,
    reader_drain_timeout: Duration,
) -> AppResult<WorkbenchShutdownReport> {
    let settings_report = settings.checkpoint_and_close_within(reader_drain_timeout)?;
    let database_report = database.checkpoint_and_close_within(reader_drain_timeout)?;
    Ok(WorkbenchShutdownReport {
        database: database_report,
        settings: settings_report,
    })
}

#[derive(Debug, Clone)]
pub struct SettingsStore(
    Arc<Mutex<Connection>>,
    Arc<Mutex<Option<Connection>>>,
    Arc<SettingsPoolState>,
);

impl SettingsStore {
    pub fn open(path: &Path) -> AppResult<Self> {
        let mut connection = connect(path)?;
        let is_memory = path == Path::new(":memory:");
        let user_version: i64 = connection.one("PRAGMA user_version", [], |row| row.get(0))?;
        let migrated_on_open = if !is_memory && schema_is_current(&connection, user_version)? {
            false
        } else {
            run_migrations(&mut connection, path, user_version)?;
            true
        };
        let unsent = if is_memory {
            None
        } else {
            Some(connect(path)?)
        };
        let read_pool = if is_memory {
            None
        } else {
            Some(SettingsReadPool::open(path, READ_POOL_SIZE)?)
        };
        Ok(Self(
            Arc::new(Mutex::new(connection)),
            Arc::new(Mutex::new(unsent)),
            Arc::new(SettingsPoolState::new(
                read_pool,
                !is_memory,
                migrated_on_open,
            )),
        ))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn in_memory() -> AppResult<Self> {
        Self::open(Path::new(":memory:"))
    }

    pub(in crate::settings_store) fn read_connection(&self) -> SettingsReadConnection<'_> {
        if let Some(pool) = self.2.read_pool.as_ref()
            && let Ok(Some(connection)) = pool.acquire_within(READ_POOL_ACQUIRE_TIMEOUT)
        {
            return SettingsReadConnection::Pooled {
                pool,
                connection: Some(connection),
            };
        }
        SettingsReadConnection::Fallback(self.lock())
    }

    pub(in crate::settings_store) fn record_write(&self) {
        self.2.record_write();
    }

    pub fn write_generation(&self) -> u64 {
        self.2.write_generation.load(Ordering::Acquire)
    }

    pub fn write_count(&self) -> u64 {
        self.2.write_count.load(Ordering::Acquire)
    }

    pub fn migrated_on_open(&self) -> bool {
        self.2.migrated_on_open
    }

    pub fn pooled_reader_available_count(&self) -> usize {
        self.2
            .read_pool
            .as_ref()
            .map_or(0, SettingsReadPool::available_count)
    }

    pub fn checked_out_read_connections(&self) -> usize {
        self.2
            .read_pool
            .as_ref()
            .map_or(0, SettingsReadPool::checked_out)
    }

    /// Closes pooled read-only connections and checkpoints/truncates the WAL on clean exit.
    pub fn checkpoint_and_close(&self) -> AppResult<()> {
        self.checkpoint_and_close_within(DEFAULT_SETTINGS_READER_DRAIN_TIMEOUT)?;
        Ok(())
    }

    /// Coalesced shutdown checkpoint helper: drains active pooled readers within
    /// `reader_drain_timeout`, drops the separate `unsent_work` connection handle
    /// before running `PRAGMA wal_checkpoint(TRUNCATE)` and `PRAGMA journal_mode = DELETE`,
    /// and skips redundant checkpoints when no writes happened since the last flush (#1443).
    pub fn checkpoint_and_close_within(
        &self,
        reader_drain_timeout: Duration,
    ) -> AppResult<SettingsShutdownReport> {
        let current_gen = self.2.write_generation.load(Ordering::Acquire);
        if let Some((saved_gen, report)) = *lock(&self.2.last_shutdown)
            && saved_gen == current_gen
        {
            return Ok(report);
        }
        let readers_drained = match self.2.read_pool.as_ref() {
            Some(pool) => pool.close_within(reader_drain_timeout),
            None => true,
        };
        // Drop the dedicated `unsent_work` connection BEFORE switching journal_mode to DELETE
        // so SQLite sees zero competing handles on `settings.db` and truncates `-wal` to 0 bytes.
        let _ = lock(&self.1).take();

        let mut report = SettingsShutdownReport {
            readers_drained,
            wal_busy: false,
            wal_log_frames: 0,
            wal_checkpointed_frames: 0,
            journal_mode_deleted: false,
        };
        if self.2.is_file_backed {
            let connection = self.lock();
            let (busy, log_frames, checkpointed_frames): (i64, i64, i64) =
                connection.one("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.try_into())?;
            report.wal_busy = busy != 0;
            report.wal_log_frames = log_frames;
            report.wal_checkpointed_frames = checkpointed_frames;
            let mode: Option<String> = connection
                .query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))
                .ok();
            report.journal_mode_deleted = mode
                .as_deref()
                .is_some_and(|m| m.eq_ignore_ascii_case("delete"));
        }
        let final_gen = self.2.write_generation.load(Ordering::Acquire);
        *lock(&self.2.last_shutdown) = Some((final_gen, report));
        Ok(report)
    }

    /// Consolidated startup snapshot read for `WorkbenchState::new()`.
    #[expect(
        clippy::type_complexity,
        reason = "SettingsStore is re-exported without exposing a new snapshot struct in lib.rs"
    )]
    pub fn startup_snapshot(
        &self,
    ) -> AppResult<(
        (
            ui_appearance::UiAppearance,
            device_preferences::DevicePreferences,
            sidebar_enrichment::SidebarEnrichment,
            agent_rail_view::AgentRailView,
        ),
        (
            browser_preferences::BrowserPreferences,
            agent_panel_preferences::AgentPanelPreferences,
            surface_preferences::SurfacePreferences,
            transcript_display::TranscriptDisplayPrefs,
        ),
        (
            editor_settings::EditorSettings,
            HashMap<String, editor_settings::EditorSettings>,
            HashSet<String>,
            HashSet<String>,
        ),
        [bool; 3],
    )> {
        let appearance = self.ui_appearance().unwrap_or_default();
        let device = self
            .device_preferences()
            .unwrap_or_else(|_| device_preferences::DevicePreferences::detected_default());
        let sidebar = self.sidebar_enrichment().unwrap_or_default();
        let rail_view = self.agent_rail_view().unwrap_or_default();
        let browser_prefs = self.browser_preferences().unwrap_or_default();
        let agent_panel = self.agent_panel_preferences().unwrap_or_default();
        let surface = self.surface_preferences().unwrap_or_default();
        let transcript = self.transcript_display_prefs().unwrap_or_default();

        let conn = self.read_connection();
        let editor = editor_settings::read(&conn)
            .unwrap_or_else(|_| editor_settings::default_editor_settings());
        let project_editor = project_editor_settings::read_all(&conn).unwrap_or_default();
        let (done_chats, planning_chats, flags) =
            project_editor_settings::read_startup_collections(&conn)?;
        drop(conn);
        Ok((
            (appearance, device, sidebar, rail_view),
            (browser_prefs, agent_panel, surface, transcript),
            (editor, project_editor, done_chats, planning_chats),
            flags,
        ))
    }
}

fn schema_is_current(connection: &Connection, user_version: i64) -> AppResult<bool> {
    if user_version != SETTINGS_SCHEMA_VERSION {
        return Ok(false);
    }
    let sentinel_json = serde_json::json!(SENTINEL_TABLES).to_string();
    let count: i64 = connection.one(
        "SELECT COUNT(*) FROM sqlite_schema
         WHERE type = 'table' AND name IN (SELECT value FROM json_each(?1))",
        [sentinel_json],
        |row| row.get(0),
    )?;
    Ok(count == SENTINEL_TABLES.len() as i64)
}

fn run_migrations(connection: &mut Connection, path: &Path, user_version: i64) -> AppResult<()> {
    let legacy_pull_requests_backed_up = pull_requests::backup_before_migrate(connection, path)?;
    let two_level_layout_backed_up = workbench_layout::backup_before_migrate(connection, path)?;
    let migration = connection.transaction().db()?;
    chat_access::migrate(&migration)?;
    turn_access::migrate(&migration)?;
    if user_version < 1 && backup::table_sql(&migration, "editor_appearance")?.is_some() {
        for (column, default) in [("line_numbers", 1), ("show_whitespace", 0)] {
            let definition =
                format!("INTEGER NOT NULL DEFAULT {default} CHECK ({column} IN (0, 1))");
            add_column(&migration, "editor_appearance", column, &definition)?;
        }
    }
    if user_version < 1 && backup::table_sql(&migration, "editor_settings")?.is_some() {
        migration.run(
            "DELETE FROM editor_settings WHERE key = 'editor.multiCursorModifier'",
            [],
        )?;
    }
    ui_appearance::migrate(&migration)?;
    editor_settings::migrate(&migration)?;
    editor_open_tabs::migrate(&migration)?;
    project_editor_settings::migrate(&migration)?;
    browser_preferences::migrate(&migration)?;
    browser_tabs::migrate(&migration)?;
    agent_chat_split::migrate(&migration)?;
    agent_rail_view::migrate(&migration)?;
    agent_panel_preferences::migrate(&migration)?;
    right_pane_tabs::migrate(&migration)?;
    artifact_preferences::migrate(&migration)?;
    harness_update_check::migrate(&migration)?;
    harness_model_listings::migrate(&migration)?;
    harness_overrides::migrate(&migration)?;
    chat_read_marks::migrate(&migration)?;
    cleanup_journal::migrate(&migration)?;
    terminal_dock::migrate(&migration)?;
    title_preferences::migrate(&migration)?;
    transcript_display::migrate(&migration)?;
    voice_preferences::migrate(&migration)?;
    workbench_layout::migrate(&migration, two_level_layout_backed_up)?;
    new_chat_defaults::migrate(&migration)?;
    custom_acp_agents::migrate(&migration).db()?;
    draft_commands::migrate(&migration)?;
    starred_models::migrate(&migration)?;
    saved_thread_views::migrate(&migration)?;
    archived_threads::migrate(&migration)?;
    cross_host_side_threads::migrate(&migration)?;
    window_placement::migrate(&migration)?;
    pull_requests::migrate(&migration, legacy_pull_requests_backed_up)?;
    remote_hosts::migrate(&migration)?;
    device_preferences::migrate(&migration)?;
    sidebar_enrichment::migrate(&migration)?;
    surface_preferences::migrate(&migration)?;
    tray_preferences::migrate(&migration)?;
    keyboard_shortcuts::migrate(&migration)?;
    last_seen::migrate(&migration)?;
    deleted_worktrees::migrate(&migration)?;
    skipped_questions::migrate(&migration)?;
    onboarding::migrate(&migration)?;
    unsent_work::migrate(&migration)?;
    if user_version < 1 {
        migration.script(
            "DROP TABLE IF EXISTS browser_developer_mode;
                 DROP TABLE IF EXISTS browser_cdp_audit;
                 DROP TABLE IF EXISTS overview_section_preferences;
                 DROP TABLE IF EXISTS agent_overview_state;",
        )?;
        migration.run(
            "DELETE FROM project_editor_settings WHERE key = 'editor.multiCursorModifier'",
            [],
        )?;
    }
    let upgrades_complete =
        !workbench_layout::needs_upgrade(&migration)? && !pull_requests::needs_upgrade(&migration)?;
    if upgrades_complete && user_version < SETTINGS_SCHEMA_VERSION {
        migration
            .pragma_update(None, "user_version", SETTINGS_SCHEMA_VERSION)
            .db()?;
    }
    migration.commit().db()?;
    Ok(())
}

fn connect(path: &Path) -> AppResult<Connection> {
    let connection = Connection::open(path).db()?;
    connection.pragma_update(None, "journal_mode", "WAL").db()?;
    connection
        .pragma_update(None, "synchronous", "NORMAL")
        .db()?;
    connection.pragma_update(None, "busy_timeout", 5_000).db()?;
    connection.pragma_update(None, "cache_size", -512).db()?;
    connection
        .pragma_update(None, "wal_autocheckpoint", 256)
        .db()?;
    connection
        .pragma_update(None, "journal_size_limit", 4 * 1024 * 1024)
        .db()?;
    Ok(connection)
}

/// A yes or no choice in a table of one row. A choice never made counts as yes.
impl SingleRow {
    fn choice(&self, connection: &Connection) -> AppResult<bool> {
        Ok(self.read(connection, |row| row.get(0))?.unwrap_or(true))
    }
}
