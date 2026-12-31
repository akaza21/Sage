//! In-process `sage-lsp` runtime bridge: lifecycle-bounded LSP manager,
//! cached UI snapshot, on-save CLI linters, and SHA-256 integrity-checked downloads.

#[path = "lsp/helpers.rs"]
mod helpers;
#[path = "lsp/install.rs"]
mod install;
#[path = "lsp/snapshot.rs"]
mod snapshot;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sage_core::sync::lock;
use sage_domain::resource::ResourceRef;
use sage_lsp::{
    DiagnosticCounts, DiagnosticsStore, LiveServerInfo, LspActivationMode, LspManager,
    LspManagerConfig, LspPaths, ServerId, ServerKey, ServerSpec, ToolKind, spec_for,
};
use sage_repo_state::FilesOnDisk;
use sage_workbench_store::{EditorSettings, SettingsStore};
use tokio::sync::broadcast;

pub use self::helpers::{
    LspRuntimeEvent, ProblemScopeFilter, ProblemSeverityFilter, classify_lsp_event,
    filter_diagnostics, resolve_problem_resource,
};
use self::helpers::{
    run_linters_for_file, spawn_files_on_disk_loop, spawn_manager_event_loop,
    spawn_refresh_installed, sync_mode_impl,
};
use self::snapshot::{
    DiagCountsCache, ProbeGate, ReadOnlyDefRegistry, build_catalog_entry, build_server_override,
    load_manager_overrides, parse_mode_from_editor_settings, pick_preferred_lsp,
    resolve_installed_pair, rust_analyzer_key, update_snapshot,
};
pub use self::snapshot::{
    LspCatalogEntry, LspDownloadState, LspUiSnapshot, StartError, parse_lsp_mode,
};
use super::{BackendEvent, RuntimeEvent};

const LSP_RUNTIME_EVENTS_CAP: usize = 256;
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);
pub const MAX_PROBLEMS_ROWS: usize = 500;

pub struct LspRuntime {
    pub(super) manager: Arc<LspManager>,
    pub(super) paths: LspPaths,
    settings: SettingsStore,
    pub(super) tokio: tokio::runtime::Handle,
    pub(super) events_tx: broadcast::Sender<LspRuntimeEvent>,
    runtime_events: broadcast::Sender<RuntimeEvent>,
    pub(super) snapshot: Arc<Mutex<Arc<LspUiSnapshot>>>,
    pub(super) downloads: Mutex<HashMap<ServerId, Arc<AtomicBool>>>,
    diag_counts_cache: Mutex<DiagCountsCache>,
    read_only_defs: Mutex<ReadOnlyDefRegistry>,
    workspace_modes: Mutex<HashMap<String, LspActivationMode>>,
    probe_gate: Arc<ProbeGate>,
    shutting_down: Arc<AtomicBool>,
}

impl LspRuntime {
    pub(super) fn new(
        profile_dir: &Path,
        settings: &SettingsStore,
        tokio: &tokio::runtime::Handle,
        runtime_events: &broadcast::Sender<RuntimeEvent>,
        files_on_disk: broadcast::Receiver<FilesOnDisk>,
    ) -> Arc<Self> {
        let paths = LspPaths::new(profile_dir);
        let (overrides, disabled_servers) = load_manager_overrides(settings);
        let manager = Arc::new(LspManager::new(LspManagerConfig {
            paths: Some(paths.clone()),
            overrides,
            disabled_servers,
            ..Default::default()
        }));
        let (events_tx, _) = broadcast::channel(LSP_RUNTIME_EVENTS_CAP);
        let snapshot = Arc::new(Mutex::new(Arc::new(LspUiSnapshot::from_startup(
            settings, &paths,
        ))));
        let shutting_down = Arc::new(AtomicBool::new(false));
        spawn_manager_event_loop(
            &manager,
            &snapshot,
            &events_tx,
            runtime_events,
            &shutting_down,
            tokio,
        );
        spawn_files_on_disk_loop(&manager, files_on_disk, tokio);
        Arc::new(Self {
            manager,
            paths,
            settings: settings.clone(),
            tokio: tokio.clone(),
            events_tx,
            runtime_events: runtime_events.clone(),
            snapshot,
            downloads: Mutex::default(),
            diag_counts_cache: Mutex::default(),
            read_only_defs: Mutex::default(),
            workspace_modes: Mutex::default(),
            probe_gate: Arc::default(),
            shutting_down,
        })
    }

    pub fn manager(&self) -> &Arc<LspManager> {
        &self.manager
    }
    pub fn diagnostics(&self) -> &Arc<DiagnosticsStore> {
        self.manager.diagnostics()
    }
    pub fn subscribe(&self) -> broadcast::Receiver<LspRuntimeEvent> {
        self.events_tx.subscribe()
    }
    pub fn snapshot(&self) -> Arc<LspUiSnapshot> {
        Arc::clone(&*lock(&self.snapshot))
    }
    pub fn mode_for_project(&self, pid: Option<&str>) -> LspActivationMode {
        parse_lsp_mode(self.settings.lsp_activation_mode(pid))
    }
    pub fn mode_from_editor_settings(settings: &EditorSettings) -> LspActivationMode {
        parse_mode_from_editor_settings(settings)
    }

    pub fn server_override(&self, id: ServerId) -> (Option<String>, bool) {
        self.snapshot()
            .overrides
            .get(&id)
            .cloned()
            .unwrap_or((None, true))
    }

    pub fn set_server_override(
        &self,
        id: ServerId,
        path: Option<&str>,
        en: bool,
    ) -> Result<(), String> {
        let norm_path = path.filter(|p| !p.trim().is_empty());
        self.settings
            .set_lsp_server_override(id.id(), norm_path, en)
            .map_err(|e| e.public_message())?;
        self.manager
            .set_server_override(id, build_server_override(id, norm_path), en);
        if !en {
            for info in &self.snapshot().live_servers {
                if info.key.server_id == id {
                    self.stop_server_async(info.key.workspace_root.clone(), id);
                }
            }
        }
        let installed = resolve_installed_pair(id, &self.paths, norm_path);
        update_snapshot(&self.snapshot, |snap| {
            snap.overrides
                .insert(id, (norm_path.map(str::to_owned), en));
            snap.set_installed(id, installed);
            if !en {
                snap.project_opt_ins.retain(|k| k.server_id != id);
            }
        });
        let _ = self.events_tx.send(LspRuntimeEvent::OverridesChanged);
        Ok(())
    }

    pub fn set_project_tool_enabled(&self, ws: PathBuf, id: ServerId, enabled: bool) {
        self.manager.set_project_tool_enabled(&ws, id, enabled);
        let key = ServerKey::new(&ws, id);
        let entry = self.server_status_for(Some(&ws), id);
        if spec_for(id).kind == ToolKind::Lsp && (entry.running || entry.starting) {
            let modes = lock(&self.workspace_modes);
            let mode = modes.get(&key.workspace_key).copied().unwrap_or_default();
            drop(modes);
            self.start_server_async(ws.clone(), id, mode, true, true);
        }
        update_snapshot(&self.snapshot, |snap| {
            if enabled {
                snap.project_opt_ins.insert(key);
            } else {
                snap.project_opt_ins.remove(&key);
            }
        });
        let _ = self.events_tx.send(LspRuntimeEvent::OverridesChanged);
        if !enabled {
            let _ = self.events_tx.send(LspRuntimeEvent::LintUpdated(
                ws,
                id,
                self.diagnostics().revision(),
            ));
        }
    }

    pub fn is_project_tool_enabled(&self, ws: &Path, id: ServerId) -> bool {
        self.manager.is_project_tool_enabled(ws, id)
    }

    pub fn sync_workspace_mode(&self, ws: &Path, mode: LspActivationMode) {
        sync_mode_impl(
            &self.manager,
            &self.snapshot,
            &self.workspace_modes,
            &self.events_tx,
            &self.tokio,
            ws,
            mode,
        );
    }

    pub fn refresh_installed_async(&self, project: Option<&Path>) {
        self.refresh_installed(Some(rust_analyzer_key(project)), true);
    }

    pub fn refresh_installed_for(&self, ws: &Path, id: ServerId) {
        let checked = (id == ServerId::RustAnalyzer).then(|| rust_analyzer_key(Some(ws)));
        self.refresh_installed(checked, false);
    }

    fn refresh_installed(&self, checked: Option<ServerKey>, force: bool) {
        spawn_refresh_installed(
            &self.paths,
            &self.snapshot,
            &self.probe_gate,
            &self.events_tx,
            &self.tokio,
            checked,
            force,
        );
    }

    pub fn clear_server_override(&self, id: ServerId) -> Result<(), String> {
        self.settings
            .clear_lsp_server_override(id.id())
            .map_err(|e| e.public_message())?;
        self.manager.clear_server_override(id);
        let installed = resolve_installed_pair(id, &self.paths, None);
        update_snapshot(&self.snapshot, |snap| {
            snap.overrides.remove(&id);
            snap.set_installed(id, installed);
        });
        let _ = self.events_tx.send(LspRuntimeEvent::OverridesChanged);
        Ok(())
    }

    pub fn preferred_lsp_for_path(&self, ws: &Path, file: &Path) -> Option<&'static ServerSpec> {
        pick_preferred_lsp(&self.snapshot(), ws, file)
    }

    pub fn live_servers_sync(&self) -> Vec<LiveServerInfo> {
        self.snapshot().live_servers.clone()
    }

    /// Zero-clone check whether `key` is currently live (`#1404`, `#1442`).
    pub fn is_server_live(&self, key: &ServerKey) -> bool {
        self.snapshot().live_servers.iter().any(|s| s.key == *key)
    }

    /// Zero-clone sync capability lookup for `key` (`#1404`, `#1442`).
    pub fn server_sync_info(&self, key: &ServerKey) -> Option<sage_lsp::ServerSyncInfo> {
        self.snapshot()
            .live_servers
            .iter()
            .find(|s| s.key == *key)
            .map(|s| sage_lsp::ServerSyncInfo {
                sync_kind: s.sync_kind,
                supports_did_save: s.supports_did_save,
                save_include_text: s.save_include_text,
            })
    }

    pub fn owner_memory_stat(&self) -> sage_resource_monitor::OwnerMemoryStat {
        let snap = self.snapshot();
        let rss: u64 = snap
            .live_servers
            .iter()
            .filter_map(|s| s.rss_bytes)
            .fold(0u64, u64::saturating_add);
        sage_resource_monitor::OwnerMemoryStat {
            owner_key: "runtime.lsp_servers".to_owned(),
            class: sage_resource_monitor::OwnerRetentionClass::ActiveCommand,
            live_bytes: rss,
            live_count: snap.live_servers.len(),
            cap_bytes: None,
            cap_count: Some(sage_lsp::MAX_LIVE_LSP_SERVERS),
            active_jobs: lock(&self.downloads).len(),
            active_subscriptions: snap.live_servers.len(),
        }
    }

    pub fn server_status_for(&self, ws: Option<&Path>, id: ServerId) -> LspCatalogEntry {
        build_catalog_entry(&self.snapshot(), ws, id)
    }

    pub fn cached_workspace_counts(&self, roots: &[PathBuf]) -> DiagnosticCounts {
        lock(&self.diag_counts_cache).get_or_compute(self.diagnostics(), roots)
    }

    pub fn register_external_definition(&self, pid: String, res: ResourceRef, path: PathBuf) {
        lock(&self.read_only_defs).register(pid, res, Some(path));
    }
    pub fn mark_read_only_resource(&self, pid: String, res: ResourceRef) {
        lock(&self.read_only_defs).register(pid, res, None);
    }
    pub fn is_read_only_resource(&self, pid: &str, res: &ResourceRef) -> bool {
        lock(&self.read_only_defs).is_read_only(pid, res)
    }
    pub fn external_definition_path(&self, pid: &str, res: &ResourceRef) -> Option<PathBuf> {
        lock(&self.read_only_defs).external_path(pid, res)
    }
    pub fn set_shown_workspaces(&self, roots: &[PathBuf]) {
        self.manager.set_shown_workspaces(roots);
    }
    pub fn set_editor_active(&self, active: bool) {
        self.manager.set_editor_active(active);
    }
    pub async fn reap_idle_servers(&self) -> usize {
        self.manager.reap_idle_servers().await
    }

    pub async fn reap_idle_servers_with_pressure(&self, under_memory_pressure: bool) -> usize {
        self.manager
            .reap_idle_servers_with_pressure(under_memory_pressure)
            .await
    }
    pub fn shutdown_all_blocking(&self) {
        self.shutting_down.store(true, Ordering::Release);
        for c in lock(&self.downloads).values() {
            c.store(true, Ordering::Release);
        }
        let (h, mgr) = (self.tokio.clone(), Arc::clone(&self.manager));
        let _ = std::thread::spawn(move || {
            h.block_on(async { tokio::time::timeout(SHUTDOWN_TIMEOUT, mgr.shutdown_all()).await })
        })
        .join();
    }

    pub fn start_server_async(
        &self,
        ws: PathBuf,
        id: ServerId,
        mode: LspActivationMode,
        user: bool,
        stop_first: bool,
    ) {
        let key = ServerKey::new(&ws, id);
        {
            let mut guard = lock(&self.snapshot);
            if guard.removing.contains(&id) || (guard.starting.contains(&key) && !stop_first) {
                return;
            }
            let mut next = (**guard).clone();
            next.starting.insert(key.clone());
            *guard = Arc::new(next);
        }
        let _ = self
            .events_tx
            .send(LspRuntimeEvent::ServerStarting(key.clone()));
        let (mgr, snap) = (Arc::clone(&self.manager), Arc::clone(&self.snapshot));
        let (ev_tx, toast_tx) = (self.events_tx.clone(), self.runtime_events.clone());
        self.tokio.spawn(async move {
            if stop_first {
                let _ = mgr.stop_server(&ws, id).await;
            }
            let res = mgr.ensure_server(&ws, id, mode, user).await;
            let live = mgr.live_servers().await;
            update_snapshot(&snap, |s| {
                s.starting.remove(&key);
                s.live_servers = live;
            });
            if let Err(err) = res {
                let msg = err.to_string();
                let _ = ev_tx.send(LspRuntimeEvent::ServerError(key, msg.clone()));
                if user {
                    let _ = toast_tx.send(RuntimeEvent::Local(BackendEvent::Toast {
                        message: msg,
                        is_error: true,
                    }));
                }
            }
        });
    }

    pub fn stop_server_async(&self, ws: PathBuf, id: ServerId) {
        let key = ServerKey::new(&ws, id);
        update_snapshot(&self.snapshot, |s| {
            s.starting.remove(&key);
        });
        self.manager.keep_stopped(key);
        let mgr = Arc::clone(&self.manager);
        self.tokio
            .spawn(async move { drop(mgr.stop_server(&ws, id).await) });
    }

    pub async fn run_linters_on_save(&self, pid: Option<&str>, ws: &Path, file: &Path) {
        let mode = self.mode_for_project(pid);
        self.sync_workspace_mode(ws, mode);
        let overrides = self.snapshot().overrides.clone();
        run_linters_for_file(
            &self.manager,
            &self.paths,
            &overrides,
            mode,
            ws,
            file,
            &self.events_tx,
        )
        .await;
    }
}

impl super::BackendRuntime {
    pub fn lsp(&self) -> &Arc<LspRuntime> {
        &self.inner.lsp
    }
}
