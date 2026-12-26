//! In-process `sage-lsp` runtime bridge: lifecycle-bounded LSP manager,
//! cached UI snapshot, on-save CLI linters, and SHA-256 integrity-checked downloads.

#[path = "lsp/helpers.rs"]
mod helpers;
#[path = "lsp/snapshot.rs"]
mod snapshot;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sage_core::sync::lock;
use sage_domain::resource::ResourceRef;
use sage_lsp::download::resolve_latest_github_release;
use sage_lsp::{
    DiagnosticCounts, DiagnosticsStore, LiveServerInfo, LspActivationMode, LspDownloadProgress,
    LspDownloadSpec, LspManager, LspManagerConfig, LspPaths, ServerId, ServerKey, ServerSpec,
    ToolKind, download_and_install, spec_for,
};
use sage_workbench_store::{EditorSettings, SettingsStore};
use tokio::sync::broadcast;

pub use self::helpers::{
    LspRuntimeEvent, ProblemScopeFilter, ProblemSeverityFilter, classify_lsp_event,
    filter_diagnostics, resolve_problem_resource,
};
use self::helpers::{
    detect_archive_format, run_install_blocking, run_linters_for_file, spawn_manager_event_loop,
    stop_all_for_server, stop_server_id_blocking,
};
use self::snapshot::{
    DiagCountsCache, ReadOnlyDefRegistry, build_catalog_entry, build_server_override,
    load_manager_overrides, parse_mode_from_editor_settings, pick_preferred_lsp,
    resolve_installed_pair, update_snapshot,
};
pub use self::snapshot::{LspCatalogEntry, LspDownloadState, LspUiSnapshot, parse_lsp_mode};
use super::BackendEvent;

const LSP_RUNTIME_EVENTS_CAP: usize = 256;
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);
pub const MAX_PROBLEMS_ROWS: usize = 500;

pub struct LspRuntime {
    manager: Arc<LspManager>,
    paths: LspPaths,
    settings: SettingsStore,
    tokio: tokio::runtime::Handle,
    events_tx: broadcast::Sender<LspRuntimeEvent>,
    backend_events: broadcast::Sender<BackendEvent>,
    snapshot: Arc<Mutex<Arc<LspUiSnapshot>>>,
    downloads: Mutex<HashMap<ServerId, Arc<AtomicBool>>>,
    diag_counts_cache: Mutex<DiagCountsCache>,
    read_only_defs: Mutex<ReadOnlyDefRegistry>,
    shutting_down: Arc<AtomicBool>,
}

impl LspRuntime {
    pub(super) fn new(
        profile_dir: &Path,
        settings: &SettingsStore,
        tokio: &tokio::runtime::Handle,
        backend_events: &broadcast::Sender<BackendEvent>,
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
            backend_events,
            &shutting_down,
            tokio,
        );
        Arc::new(Self {
            manager,
            paths,
            settings: settings.clone(),
            tokio: tokio.clone(),
            events_tx,
            backend_events: backend_events.clone(),
            snapshot,
            downloads: Mutex::default(),
            diag_counts_cache: Mutex::default(),
            read_only_defs: Mutex::default(),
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
            snap.installed.insert(id, installed);
            if !en {
                snap.project_opt_ins.retain(|k| k.server_id != id);
            }
        });
        let _ = self.events_tx.send(LspRuntimeEvent::OverridesChanged);
        Ok(())
    }

    pub fn set_project_tool_enabled(&self, ws: PathBuf, id: ServerId, enabled: bool) {
        self.manager.set_project_tool_enabled(&ws, id, enabled);
        if !enabled && matches!(spec_for(id).kind, ToolKind::Lsp | ToolKind::Both) {
            self.stop_server_async(ws.clone(), id);
        }
        let key = ServerKey::new(&ws, id);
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

    pub fn clear_server_override(&self, id: ServerId) -> Result<(), String> {
        self.settings
            .clear_lsp_server_override(id.id())
            .map_err(|e| e.public_message())?;
        self.manager.clear_server_override(id);
        let installed = resolve_installed_pair(id, &self.paths, None);
        update_snapshot(&self.snapshot, |snap| {
            snap.overrides.remove(&id);
            snap.installed.insert(id, installed);
        });
        let _ = self.events_tx.send(LspRuntimeEvent::OverridesChanged);
        Ok(())
    }

    pub fn remove_managed_install(&self, id: ServerId) -> Result<(), String> {
        stop_server_id_blocking(&self.tokio, &self.manager, id, SHUTDOWN_TIMEOUT);
        let dir = self.paths.server_dir(id);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
        }
        let custom = self.server_override(id).0;
        let installed = resolve_installed_pair(id, &self.paths, custom.as_deref());
        update_snapshot(&self.snapshot, |snap| {
            snap.installed.insert(id, installed);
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
    pub fn set_editor_active(&self, active: bool) {
        let mgr = Arc::clone(&self.manager);
        self.tokio
            .spawn(async move { mgr.set_editor_active(active).await });
    }
    pub async fn reap_idle_servers(&self) -> usize {
        self.manager.reap_idle_servers().await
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
            if guard.starting.contains(&key) && !stop_first {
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
        let (ev_tx, toast_tx) = (self.events_tx.clone(), self.backend_events.clone());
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
                    let _ = toast_tx.send(BackendEvent::Toast {
                        message: msg,
                        is_error: true,
                    });
                }
            }
        });
    }

    pub fn stop_server_async(&self, ws: PathBuf, id: ServerId) {
        let key = ServerKey::new(&ws, id);
        update_snapshot(&self.snapshot, |s| {
            s.starting.remove(&key);
        });
        let mgr = Arc::clone(&self.manager);
        self.tokio
            .spawn(async move { drop(mgr.stop_server(&ws, id).await) });
    }

    pub async fn run_linters_on_save(&self, pid: Option<&str>, ws: &Path, file: &Path) {
        let mode = self.mode_for_project(pid);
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

    pub fn start_download(self: &Arc<Self>, mut spec: LspDownloadSpec) -> Result<(), String> {
        spec.archive = detect_archive_format(&spec.url, spec.archive);
        let id = spec.server_id;
        let rt = Arc::clone(self);
        self.spawn_install_task(id, move |paths, cancel, on_prog| {
            rt.tokio.block_on(stop_all_for_server(&rt.manager, id));
            download_and_install(&spec, paths, cancel, on_prog)
        })
    }

    pub fn start_curated_install(self: &Arc<Self>, id: ServerId) -> Result<(), String> {
        let name = spec_for(id).display_name;
        let rt = Arc::clone(self);
        self.spawn_install_task(id, move |paths, cancel, on_prog| {
            on_prog(LspDownloadProgress {
                stage: "resolving".to_owned(),
                bytes_downloaded: 0,
                total_bytes: None,
                message: Some(format!("Resolving latest {name} release…")),
            });
            let spec = resolve_latest_github_release(id, cancel)?;
            rt.tokio.block_on(stop_all_for_server(&rt.manager, id));
            download_and_install(&spec, paths, cancel, on_prog)
        })
    }

    fn spawn_install_task(
        self: &Arc<Self>,
        id: ServerId,
        work: impl FnOnce(
            &LspPaths,
            &Arc<AtomicBool>,
            &mut dyn FnMut(LspDownloadProgress),
        ) -> sage_lsp::Result<PathBuf>
        + Send
        + 'static,
    ) -> Result<(), String> {
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut map = lock(&self.downloads);
            if self
                .snapshot()
                .downloads
                .get(&id)
                .is_some_and(|s| s.downloading)
            {
                return Err("Download already in progress.".into());
            }
            map.insert(id, Arc::clone(&cancel));
        }
        update_snapshot(&self.snapshot, |s| {
            s.downloads.insert(
                id,
                LspDownloadState {
                    downloading: true,
                    progress: None,
                    error: None,
                },
            );
        });
        let rt = Arc::clone(self);
        self.tokio.spawn_blocking(move || {
            let custom = rt.server_override(id).0;
            run_install_blocking(
                id,
                &rt.paths,
                &cancel,
                &rt.snapshot,
                &rt.downloads,
                &rt.events_tx,
                custom.as_deref(),
                work,
            );
        });
        Ok(())
    }

    pub fn cancel_download(&self, server_id: ServerId) {
        if let Some(cancel) = lock(&self.downloads).get(&server_id) {
            cancel.store(true, Ordering::Release);
        }
    }
}

impl super::BackendRuntime {
    pub fn lsp(&self) -> &Arc<LspRuntime> {
        &self.inner.lsp
    }
}
