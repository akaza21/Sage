use std::{
    collections::{HashMap, HashSet},
    ops::Deref,
    path::Path,
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use rusqlite::{Connection, OpenFlags};
use sage_core::error::{AppError, AppResult};
use sage_core::sync::lock;
use sage_db::columns::add_column;
use sage_db::error::SqliteResultExt;
use sage_db::query::Query;

pub(crate) mod access;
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
mod codex_asking_modes;
pub(crate) mod custom_acp_agents;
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
pub(crate) mod review_authorship;
pub(crate) mod review_snapshots;
pub(crate) mod saved_thread_views;
pub(crate) mod sidebar_enrichment;
mod single_row;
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
use single_row::SingleRow;

const SETTINGS_SCHEMA_VERSION: i64 = 1;
const READ_POOL_SIZE: usize = 2;
const READ_POOL_ACQUIRE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub(super) struct SettingsReadPool {
    idle: Mutex<Vec<Connection>>,
    available: Condvar,
    closed: AtomicBool,
}

impl SettingsReadPool {
    fn open(path: &Path, size: usize) -> AppResult<Self> {
        let mut connections = Vec::with_capacity(size);
        for _ in 0..size {
            let reader = Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .db()?;
            reader.busy_timeout(Duration::from_millis(5_000)).db()?;
            reader.pragma_update(None, "query_only", true).db()?;
            reader.pragma_update(None, "cache_size", -512).db()?;
            connections.push(reader);
        }
        Ok(Self {
            idle: Mutex::new(connections),
            available: Condvar::new(),
            closed: AtomicBool::new(false),
        })
    }

    fn acquire_within(&self, timeout: Duration) -> AppResult<Option<Connection>> {
        let deadline = Instant::now() + timeout;
        let mut idle = lock(&self.idle);
        loop {
            if self.closed.load(Ordering::Acquire) {
                return Ok(None);
            }
            if let Some(connection) = idle.pop() {
                return Ok(Some(connection));
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return Err(AppError::ResourceLimit(
                    "Settings read pool is busy; timed out waiting for a reader".into(),
                ));
            };
            let (guard, result) = self
                .available
                .wait_timeout(idle, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            idle = guard;
            if result.timed_out() && idle.is_empty() && !self.closed.load(Ordering::Acquire) {
                return Err(AppError::ResourceLimit(
                    "Settings read pool is busy; timed out waiting for a reader".into(),
                ));
            }
        }
    }

    fn release(&self, connection: Connection) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        let mut idle = lock(&self.idle);
        if !self.closed.load(Ordering::Acquire) {
            idle.push(connection);
            self.available.notify_one();
        }
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let mut idle = lock(&self.idle);
        idle.clear();
        self.available.notify_all();
    }
}

#[derive(Debug)]
pub(super) struct SettingsPoolState {
    read_pool: Option<SettingsReadPool>,
    is_file_backed: bool,
}

pub(super) enum SettingsReadConnection<'a> {
    Pooled {
        pool: &'a SettingsReadPool,
        connection: Option<Connection>,
    },
    Fallback(MutexGuard<'a, Connection>),
}

impl Deref for SettingsReadConnection<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        match self {
            Self::Pooled { connection, .. } => {
                connection.as_ref().expect("pooled connection present")
            }
            Self::Fallback(guard) => guard,
        }
    }
}

impl Drop for SettingsReadConnection<'_> {
    fn drop(&mut self) {
        if let Self::Pooled { pool, connection } = self
            && let Some(connection) = connection.take()
        {
            pool.release(connection);
        }
    }
}

#[derive(Debug, Clone)]
pub struct SettingsStore(
    Arc<Mutex<Connection>>,
    Arc<Mutex<Connection>>,
    Arc<SettingsPoolState>,
);

impl SettingsStore {
    pub fn open(path: &Path) -> AppResult<Self> {
        let mut connection = connect(path)?;
        let is_memory = path == Path::new(":memory:");
        let user_version: i64 = connection.one("PRAGMA user_version", [], |row| row.get(0))?;
        let legacy_pull_requests_backed_up =
            pull_requests::backup_before_migrate(&connection, path)?;
        let two_level_layout_backed_up =
            workbench_layout::backup_before_migrate(&connection, path)?;
        {
            let migration = connection.transaction().db()?;
            migration.script(
                "CREATE TABLE IF NOT EXISTS session_access_mode (
                   singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
                   mode TEXT NOT NULL CHECK (mode IN ('readOnly', 'ask', 'workspaceWrite'))
                 ) STRICT;",
            )?;
            access::migrate(&migration)?;
            chat_access::migrate(&migration)?;
            turn_access::migrate(&migration)?;
            if user_version < SETTINGS_SCHEMA_VERSION
                && backup::table_sql(&migration, "editor_appearance")?.is_some()
            {
                for (column, default) in [("line_numbers", 1), ("show_whitespace", 0)] {
                    let definition =
                        format!("INTEGER NOT NULL DEFAULT {default} CHECK ({column} IN (0, 1))");
                    add_column(&migration, "editor_appearance", column, &definition)?;
                }
            }
            if user_version < SETTINGS_SCHEMA_VERSION
                && backup::table_sql(&migration, "editor_settings")?.is_some()
            {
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
            artifact_preferences::migrate(&migration)?;
            harness_update_check::migrate(&migration)?;
            harness_model_listings::migrate(&migration)?;
            harness_overrides::migrate(&migration)?;
            chat_read_marks::migrate(&migration)?;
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
            window_placement::migrate(&migration)?;
            pull_requests::migrate(&migration, legacy_pull_requests_backed_up)?;
            device_preferences::migrate(&migration)?;
            sidebar_enrichment::migrate(&migration)?;
            surface_preferences::migrate(&migration)?;
            tray_preferences::migrate(&migration)?;
            keyboard_shortcuts::migrate(&migration)?;
            last_seen::migrate(&migration)?;
            onboarding::migrate(&migration)?;
            if user_version < SETTINGS_SCHEMA_VERSION {
                // P3-6 / PR-04b: drop retired tables and dead editor.multiCursorModifier key once.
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
                migration
                    .pragma_update(None, "user_version", SETTINGS_SCHEMA_VERSION)
                    .db()?;
            }
            migration.commit().db()?;
        }
        let unsent = connect(path)?;
        unsent_work::migrate(&unsent)?;
        let read_pool = if is_memory {
            None
        } else {
            Some(SettingsReadPool::open(path, READ_POOL_SIZE)?)
        };
        Ok(Self(
            Arc::new(Mutex::new(connection)),
            Arc::new(Mutex::new(unsent)),
            Arc::new(SettingsPoolState {
                read_pool,
                is_file_backed: !is_memory,
            }),
        ))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn in_memory() -> AppResult<Self> {
        Self::open(Path::new(":memory:"))
    }

    pub(super) fn read_connection(&self) -> SettingsReadConnection<'_> {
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

    pub fn pooled_reader_available_count(&self) -> usize {
        self.2
            .read_pool
            .as_ref()
            .filter(|pool| !pool.closed.load(Ordering::Acquire))
            .map_or(0, |pool| lock(&pool.idle).len())
    }

    /// Closes pooled read-only connections and checkpoints/truncates the WAL on clean exit.
    pub fn checkpoint_and_close(&self) -> AppResult<()> {
        if let Some(pool) = &self.2.read_pool {
            pool.close();
        }
        if self.2.is_file_backed {
            let _unsent = lock(&self.1);
            let connection = self.lock();
            let _: (i64, i64, i64) =
                connection.one("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.try_into())?;
            let _ = connection.pragma_update(None, "journal_mode", "DELETE");
        }
        Ok(())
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
