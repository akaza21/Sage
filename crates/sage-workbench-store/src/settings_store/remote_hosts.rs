use std::sync::MutexGuard;

use rusqlite::{Connection, OptionalExtension, params};
use sage_acp_core::sanitize_device_name;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::SettingsStore;

pub const MAX_REMOTE_HOSTS: usize = 32;
const DEFAULT_CONNECT_TIMEOUT_SECS: i64 = 15;
const MAX_CONNECT_TIMEOUT_SECS: i64 = 300;
const MAX_ROUTES_PER_HOST: usize = 16;

macro_rules! wire_str_enum {
    ($vis:vis enum $name:ident $(default $def:ident)? { $($(#[$meta:meta])* $var:ident => $lit:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        $vis enum $name { $($(#[$meta])* $var,)+ }
        impl $name {
            pub const fn as_str(self) -> &'static str { match self { $(Self::$var => $lit,)+ } }
            pub fn parse(raw: &str) -> Option<Self> { match raw { $($lit => Some(Self::$var),)+ _ => None } }
        }
        $(impl Default for $name { fn default() -> Self { Self::$def } })?
    };
}

wire_str_enum! {
    pub enum IdleShutdownPolicy default Exit30m {
        #[serde(rename = "exit30m")] Exit30m => "exit30m",
        #[serde(rename = "keepAlive")] KeepAlive => "keepAlive",
    }
}
wire_str_enum! {
    pub enum RemoteHostOsKind {
        #[serde(rename = "linux")] Linux => "linux",
        #[serde(rename = "macOs")] MacOs => "macOs",
        #[serde(rename = "windows")] Windows => "windows",
    }
}
wire_str_enum! {
    pub enum RemoteHostArch {
        #[serde(rename = "x86_64")] X86_64 => "x86_64",
        #[serde(rename = "aarch64")] Aarch64 => "aarch64",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHostSshTarget {
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
    pub proxy_jump: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RemoteHostRoute {
    TailscaleServeWss { url: String },
    TailscaleSsh { target: RemoteHostSshTarget },
    DirectSsh { target: RemoteHostSshTarget },
}

impl RemoteHostRoute {
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::TailscaleServeWss { .. } => "tailscaleServeWss",
            Self::TailscaleSsh { .. } => "tailscaleSsh",
            Self::DirectSsh { .. } => "directSsh",
        }
    }

    const fn priority_rank(&self) -> u8 {
        match self {
            Self::TailscaleServeWss { .. } => 3,
            Self::TailscaleSsh { .. } => 2,
            Self::DirectSsh { .. } => 1,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHostSummaryCache {
    pub project_count: u32,
    pub thread_count: u32,
    pub active_turns: u32,
    pub open_requests: u32,
    pub host_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteHostRecord {
    pub host_id: String,
    pub display_name: String,
    pub routes: Vec<RemoteHostRoute>,
    pub preferred_route_kind: Option<String>,
    pub os_kind: Option<RemoteHostOsKind>,
    pub arch: Option<RemoteHostArch>,
    pub tailnet_name: Option<String>,
    pub always_on: bool,
    pub auto_connect: bool,
    pub idle_shutdown_policy: IdleShutdownPolicy,
    pub max_access_mode: SessionAccessMode,
    pub connect_timeout_secs: u16,
    pub last_seen_ms: Option<i64>,
    pub cached_summary: Option<RemoteHostSummaryCache>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteHostsPreferences {
    pub auto_discover_tailscale: bool,
    pub auto_import_ssh_config: bool,
    pub default_idle_policy: IdleShutdownPolicy,
    pub default_connect_timeout_secs: u16,
}

impl Default for RemoteHostsPreferences {
    fn default() -> Self {
        Self {
            auto_discover_tailscale: true,
            auto_import_ssh_config: true,
            default_idle_policy: IdleShutdownPolicy::Exit30m,
            default_connect_timeout_secs: DEFAULT_CONNECT_TIMEOUT_SECS as u16,
        }
    }
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS remote_hosts (
               host_id TEXT PRIMARY KEY, display_name TEXT NOT NULL, routes_json TEXT NOT NULL,
               preferred_route_kind TEXT, os_kind TEXT, arch TEXT, tailnet_name TEXT,
               always_on INTEGER NOT NULL DEFAULT 1 CHECK (always_on IN (0, 1)),
               auto_connect INTEGER NOT NULL DEFAULT 1 CHECK (auto_connect IN (0, 1)),
               idle_shutdown_policy TEXT NOT NULL DEFAULT 'exit30m' CHECK (idle_shutdown_policy IN ('exit30m', 'keepAlive')),
               max_access_mode TEXT NOT NULL DEFAULT 'auto' CHECK (max_access_mode IN ('readOnly', 'plan', 'ask', 'acceptEdits', 'workspaceWrite', 'auto')),
               connect_timeout_secs INTEGER NOT NULL DEFAULT 15, last_seen_ms INTEGER, cached_summary_json TEXT
             ) STRICT;
             CREATE TABLE IF NOT EXISTS remote_hosts_preferences (
               singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
               auto_discover_tailscale INTEGER NOT NULL DEFAULT 1 CHECK (auto_discover_tailscale IN (0, 1)),
               auto_import_ssh_config INTEGER NOT NULL DEFAULT 1 CHECK (auto_import_ssh_config IN (0, 1)),
               default_idle_policy TEXT NOT NULL DEFAULT 'exit30m' CHECK (default_idle_policy IN ('exit30m', 'keepAlive')),
               default_connect_timeout_secs INTEGER NOT NULL DEFAULT 15
             ) STRICT;",
        )
        .db()?;
    Ok(())
}

fn invalid(msg: &str) -> AppError {
    AppError::InvalidRequest(msg.into())
}

fn access_mode_str(mode: SessionAccessMode) -> AppResult<&'static str> {
    match mode {
        SessionAccessMode::ReadOnly => Ok("readOnly"),
        SessionAccessMode::Plan => Ok("plan"),
        SessionAccessMode::Ask => Ok("ask"),
        SessionAccessMode::AcceptEdits => Ok("acceptEdits"),
        SessionAccessMode::WorkspaceWrite => Ok("workspaceWrite"),
        SessionAccessMode::Auto => Ok("auto"),
        SessionAccessMode::FullAccess => Err(invalid("fullAccess cannot be stored")),
    }
}

fn validate_host_id(raw: &str) -> AppResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
        return Err(invalid("invalid remote host id"));
    }
    Ok(trimmed.to_owned())
}

fn valid_ssh_tok(val: &str) -> bool {
    !val.is_empty()
        && !val.starts_with('-')
        && !val.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn to_json<T: Serialize>(value: &T) -> AppResult<String> {
    serde_json::to_string(value).map_err(|e| AppError::InvalidRequest(e.to_string()))
}

fn validate_routes(routes: &[RemoteHostRoute]) -> AppResult<Vec<RemoteHostRoute>> {
    if routes.is_empty() || routes.len() > MAX_ROUTES_PER_HOST {
        return Err(invalid("remote host requires 1..=16 routes"));
    }
    let mut deduped = Vec::with_capacity(routes.len());
    for route in routes {
        match route {
            RemoteHostRoute::TailscaleServeWss { url } => {
                let u = url.trim();
                let bad = !(u.starts_with("wss://") || u.starts_with("https://"))
                    || u.contains('@')
                    || u.contains('?')
                    || u.contains('#')
                    || u.chars().any(char::is_control);
                if bad {
                    return Err(invalid("invalid Tailscale WSS route URL"));
                }
            }
            RemoteHostRoute::TailscaleSsh { target } | RemoteHostRoute::DirectSsh { target } => {
                let bad_u = target.user.as_deref().is_some_and(|u| !valid_ssh_tok(u));
                if !valid_ssh_tok(&target.host) || target.port == Some(0) || bad_u {
                    return Err(invalid("invalid SSH route target"));
                }
            }
        }
        if !deduped.contains(route) {
            deduped.push(route.clone());
        }
    }
    deduped.sort_by_key(|b| std::cmp::Reverse(b.priority_rank()));
    Ok(deduped)
}

fn row_to_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<RemoteHostRecord> {
    let routes_json: String = row.get(2)?;
    let summary_json: Option<String> = row.get(13)?;
    Ok(RemoteHostRecord {
        host_id: row.get(0)?,
        display_name: row.get(1)?,
        routes: serde_json::from_str(&routes_json).unwrap_or_default(),
        preferred_route_kind: row.get(3)?,
        os_kind: row
            .get::<_, Option<String>>(4)?
            .as_deref()
            .and_then(RemoteHostOsKind::parse),
        arch: row
            .get::<_, Option<String>>(5)?
            .as_deref()
            .and_then(RemoteHostArch::parse),
        tailnet_name: row.get(6)?,
        always_on: row.get::<_, i64>(7)? != 0,
        auto_connect: row.get::<_, i64>(8)? != 0,
        idle_shutdown_policy: IdleShutdownPolicy::parse(&row.get::<_, String>(9)?)
            .unwrap_or_default(),
        max_access_mode: match row.get::<_, String>(10)?.as_str() {
            "readOnly" => SessionAccessMode::ReadOnly,
            "plan" => SessionAccessMode::Plan,
            "ask" => SessionAccessMode::Ask,
            "acceptEdits" => SessionAccessMode::AcceptEdits,
            "workspaceWrite" => SessionAccessMode::WorkspaceWrite,
            _ => SessionAccessMode::Auto,
        },
        connect_timeout_secs: row.get::<_, i64>(11)?.clamp(1, MAX_CONNECT_TIMEOUT_SECS) as u16,
        last_seen_ms: row.get(12)?,
        cached_summary: summary_json
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok()),
    })
}

const SELECT_COLS: &str = "SELECT host_id, display_name, routes_json, preferred_route_kind, \
    os_kind, arch, tailnet_name, always_on, auto_connect, idle_shutdown_policy, \
    max_access_mode, connect_timeout_secs, last_seen_ms, cached_summary_json FROM remote_hosts";

impl SettingsStore {
    fn lock_conn(&self) -> MutexGuard<'_, Connection> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn list_remote_hosts(&self) -> AppResult<Vec<RemoteHostRecord>> {
        let conn = self.lock_conn();
        let mut stmt = conn
            .prepare(&format!("{SELECT_COLS} ORDER BY rowid LIMIT ?1"))
            .db()?;
        let rows = stmt
            .query_map([MAX_REMOTE_HOSTS as i64], row_to_record)
            .db()?;
        rows.collect::<Result<Vec<_>, _>>().db()
    }

    pub fn get_remote_host(&self, host_id: &str) -> AppResult<Option<RemoteHostRecord>> {
        let host_id = validate_host_id(host_id)?;
        let conn = self.lock_conn();
        conn.query_row(
            &format!("{SELECT_COLS} WHERE host_id = ?1"),
            [host_id],
            row_to_record,
        )
        .optional()
        .db()
    }

    pub fn upsert_remote_host(&self, mut record: RemoteHostRecord) -> AppResult<RemoteHostRecord> {
        record.host_id = validate_host_id(&record.host_id)?;
        record.display_name = sanitize_device_name(&record.display_name)
            .ok_or_else(|| invalid("remote host name cannot be empty"))?;
        record.routes = validate_routes(&record.routes)?;
        record.connect_timeout_secs = record
            .connect_timeout_secs
            .clamp(1, MAX_CONNECT_TIMEOUT_SECS as u16);
        record.tailnet_name = record
            .tailnet_name
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty());
        if record
            .tailnet_name
            .as_deref()
            .is_some_and(|t| t.chars().any(char::is_control))
        {
            return Err(invalid("invalid tailnet name"));
        }
        let access = access_mode_str(record.max_access_mode)?;
        let routes_json = to_json(&record.routes)?;
        let summary_json = record.cached_summary.as_ref().map(to_json).transpose()?;
        let changed = self.lock_conn().execute(
            "INSERT INTO remote_hosts (host_id, display_name, routes_json, preferred_route_kind, os_kind, arch, tailnet_name, always_on, auto_connect, idle_shutdown_policy, max_access_mode, connect_timeout_secs, last_seen_ms, cached_summary_json)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14
             WHERE (SELECT COUNT(*) FROM remote_hosts WHERE host_id <> ?1) < ?15
             ON CONFLICT(host_id) DO UPDATE SET display_name=excluded.display_name, routes_json=excluded.routes_json, preferred_route_kind=excluded.preferred_route_kind, os_kind=excluded.os_kind, arch=excluded.arch, tailnet_name=excluded.tailnet_name, always_on=excluded.always_on, auto_connect=excluded.auto_connect, idle_shutdown_policy=excluded.idle_shutdown_policy, max_access_mode=excluded.max_access_mode, connect_timeout_secs=excluded.connect_timeout_secs, last_seen_ms=excluded.last_seen_ms, cached_summary_json=excluded.cached_summary_json",
            params![
                record.host_id, record.display_name, routes_json, record.preferred_route_kind,
                record.os_kind.map(RemoteHostOsKind::as_str), record.arch.map(RemoteHostArch::as_str),
                record.tailnet_name, i64::from(record.always_on), i64::from(record.auto_connect),
                record.idle_shutdown_policy.as_str(), access, i64::from(record.connect_timeout_secs),
                record.last_seen_ms, summary_json, MAX_REMOTE_HOSTS as i64,
            ],
        ).db()?;
        if changed == 0 {
            return Err(AppError::InvalidRequest(format!(
                "At most {MAX_REMOTE_HOSTS} remote hosts can be configured."
            )));
        }
        Ok(record)
    }

    pub fn promote_host_instance_id(
        &self,
        pending_id: &str,
        instance_id: &str,
        merged_routes: Vec<RemoteHostRoute>,
    ) -> AppResult<RemoteHostRecord> {
        let pending_id = validate_host_id(pending_id)?;
        let canonical_id = Uuid::parse_str(instance_id.trim())
            .map_err(|_| invalid("instance_id must be a valid UUID"))?
            .hyphenated()
            .to_string();
        let mut conn = self.lock_conn();
        let tx = conn.transaction().db()?;
        let sql = format!("{SELECT_COLS} WHERE host_id = ?1");
        let load = |id: &str| tx.query_row(&sql, [id], row_to_record).optional().db();
        let (pending, existing) = (load(&pending_id)?, load(&canonical_id)?);
        let mut target = match (existing, pending) {
            (Some(mut base), Some(pend)) if pending_id != canonical_id => {
                base.routes.extend(pend.routes);
                base.routes.extend(merged_routes);
                base.preferred_route_kind = base.preferred_route_kind.or(pend.preferred_route_kind);
                base.os_kind = base.os_kind.or(pend.os_kind);
                base.arch = base.arch.or(pend.arch);
                base.tailnet_name = base.tailnet_name.or(pend.tailnet_name);
                tx.execute("DELETE FROM remote_hosts WHERE host_id = ?1", [&pending_id])
                    .db()?;
                base
            }
            (Some(mut base), _) => {
                base.routes.extend(merged_routes);
                base
            }
            (None, Some(mut pend)) => {
                pend.host_id = canonical_id.clone();
                pend.routes.extend(merged_routes);
                tx.execute(
                    "UPDATE remote_hosts SET host_id = ?1 WHERE host_id = ?2",
                    [&canonical_id, &pending_id],
                )
                .db()?;
                pend
            }
            (None, None) => return Err(invalid("remote host record not found")),
        };
        target.routes = validate_routes(&target.routes)?;
        let routes_json = to_json(&target.routes)?;
        tx.execute(
            "UPDATE remote_hosts SET routes_json=?2, preferred_route_kind=?3, os_kind=?4, arch=?5, tailnet_name=?6 WHERE host_id=?1",
            params![&target.host_id, routes_json, target.preferred_route_kind, target.os_kind.map(RemoteHostOsKind::as_str), target.arch.map(RemoteHostArch::as_str), target.tailnet_name],
        ).db()?;
        tx.commit().db()?;
        Ok(target)
    }

    pub fn delete_remote_host(&self, host_id: &str) -> AppResult<()> {
        let host_id = validate_host_id(host_id)?;
        self.lock_conn()
            .execute("DELETE FROM remote_hosts WHERE host_id = ?1", [host_id])
            .db()?;
        Ok(())
    }

    pub fn update_remote_host_runtime_cache(
        &self,
        host_id: &str,
        last_seen_ms: i64,
        os_kind: Option<RemoteHostOsKind>,
        arch: Option<RemoteHostArch>,
        summary: Option<RemoteHostSummaryCache>,
    ) -> AppResult<()> {
        let host_id = validate_host_id(host_id)?;
        let summary_json = summary.as_ref().map(to_json).transpose()?;
        self.lock_conn().execute(
            "UPDATE remote_hosts SET last_seen_ms=?2, os_kind=COALESCE(?3,os_kind), arch=COALESCE(?4,arch), cached_summary_json=COALESCE(?5,cached_summary_json) WHERE host_id=?1",
            params![host_id, last_seen_ms, os_kind.map(RemoteHostOsKind::as_str), arch.map(RemoteHostArch::as_str), summary_json],
        ).db()?;
        Ok(())
    }

    pub fn remote_hosts_preferences(&self) -> AppResult<RemoteHostsPreferences> {
        let row: Option<(i64, i64, String, i64)> = self.lock_conn()
            .query_row("SELECT auto_discover_tailscale, auto_import_ssh_config, default_idle_policy, default_connect_timeout_secs FROM remote_hosts_preferences WHERE singleton = 1", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .optional().db()?;
        let Some((ts, ssh, policy, timeout)) = row else {
            return Ok(RemoteHostsPreferences::default());
        };
        Ok(RemoteHostsPreferences {
            auto_discover_tailscale: ts != 0,
            auto_import_ssh_config: ssh != 0,
            default_idle_policy: IdleShutdownPolicy::parse(&policy).unwrap_or_default(),
            default_connect_timeout_secs: timeout.clamp(1, MAX_CONNECT_TIMEOUT_SECS) as u16,
        })
    }

    pub fn set_remote_hosts_preferences(
        &self,
        mut prefs: RemoteHostsPreferences,
    ) -> AppResult<RemoteHostsPreferences> {
        prefs.default_connect_timeout_secs = prefs
            .default_connect_timeout_secs
            .clamp(1, MAX_CONNECT_TIMEOUT_SECS as u16);
        self.lock_conn().execute(
            "INSERT INTO remote_hosts_preferences (singleton, auto_discover_tailscale, auto_import_ssh_config, default_idle_policy, default_connect_timeout_secs) VALUES (1, ?1, ?2, ?3, ?4)
             ON CONFLICT(singleton) DO UPDATE SET auto_discover_tailscale=excluded.auto_discover_tailscale, auto_import_ssh_config=excluded.auto_import_ssh_config, default_idle_policy=excluded.default_idle_policy, default_connect_timeout_secs=excluded.default_connect_timeout_secs",
            params![i64::from(prefs.auto_discover_tailscale), i64::from(prefs.auto_import_ssh_config), prefs.default_idle_policy.as_str(), i64::from(prefs.default_connect_timeout_secs)],
        ).db()?;
        Ok(prefs)
    }
}
