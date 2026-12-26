//! In-process `sage-lsp` runtime bridge: lifecycle-bounded LSP manager,
//! on-save CLI linters, SHA-256 verified downloads, and event forwarding.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lsp_types::{DiagnosticSeverity, Uri};
use sage_core::sync::lock;
use sage_domain::resource::ResourceRef;
use sage_lsp::{
    DiagnosticsStore, LiveServerInfo, LspActivationMode, LspDownloadProgress, LspDownloadSpec,
    LspError, LspEvent, LspManager, LspManagerConfig, LspPaths, ServerId, ServerKey,
    ServerOverride, ServerSpec, StoredDiagnostic, ToolKind, canonical_uri_key,
    download_and_install, path_to_uri, resolve_binary, servers_for_path, spec_for, uri_to_path,
};
use sage_workbench_store::SettingsStore;
use tokio::sync::broadcast::{self, error::RecvError};

use super::BackendEvent;

const LSP_RUNTIME_EVENTS_CAP: usize = 256;
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);
pub const MAX_PROBLEMS_ROWS: usize = 500;

#[derive(Debug, Clone)]
pub enum LspRuntimeEvent {
    Lsp(LspEvent),
    LintUpdated(PathBuf, ServerId, u64),
    ServerStarting(ServerKey),
    ServerError(ServerKey, String),
    DownloadProgress(ServerId, LspDownloadProgress),
    DownloadFinished(ServerId, Result<PathBuf, String>),
    OverridesChanged,
}

#[derive(Debug, Clone, Default)]
pub struct LspDownloadState {
    pub downloading: bool,
    pub progress: Option<LspDownloadProgress>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct LspCatalogEntry {
    pub spec: &'static ServerSpec,
    pub installed_path: Option<PathBuf>,
    pub managed_installed: bool,
    pub custom_path: Option<String>,
    pub enabled: bool,
    pub running: bool,
    pub starting: bool,
    pub rss_bytes: Option<u64>,
    pub download: Option<LspDownloadState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProblemSeverityFilter {
    #[default]
    All,
    Errors,
    Warnings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProblemScopeFilter {
    #[default]
    Workspace,
    CurrentFile,
}

pub struct LspRuntime {
    manager: Arc<LspManager>,
    paths: LspPaths,
    settings: SettingsStore,
    tokio: tokio::runtime::Handle,
    events_tx: broadcast::Sender<LspRuntimeEvent>,
    backend_events: broadcast::Sender<BackendEvent>,
    starting: Arc<Mutex<HashSet<ServerKey>>>,
    downloads: Mutex<HashMap<ServerId, (LspDownloadState, Arc<AtomicBool>)>>,
}

impl LspRuntime {
    pub(super) fn new(
        profile_dir: &Path,
        settings: &SettingsStore,
        tokio: &tokio::runtime::Handle,
        backend_events: &broadcast::Sender<BackendEvent>,
    ) -> Arc<Self> {
        let paths = LspPaths::new(profile_dir);
        let overrides = load_manager_overrides(settings);
        let manager = Arc::new(LspManager::new(LspManagerConfig {
            paths: Some(paths.clone()),
            overrides,
            ..Default::default()
        }));
        let (events_tx, _) = broadcast::channel(LSP_RUNTIME_EVENTS_CAP);
        let (mut rx, tx) = (manager.subscribe(), events_tx.clone());
        tokio.spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(ev) => drop(tx.send(LspRuntimeEvent::Lsp(ev))),
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => break,
                }
            }
        });
        Arc::new(Self {
            manager,
            paths,
            settings: settings.clone(),
            tokio: tokio.clone(),
            events_tx,
            backend_events: backend_events.clone(),
            starting: Arc::default(),
            downloads: Mutex::default(),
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
    pub fn mode_for_project(&self, pid: Option<&str>) -> LspActivationMode {
        parse_lsp_mode(self.settings.lsp_activation_mode(pid))
    }

    pub fn server_override(&self, id: ServerId) -> (Option<String>, bool) {
        self.settings
            .lsp_server_overrides()
            .ok()
            .and_then(|m| m.get(id.id()).cloned())
            .unwrap_or((None, true))
    }

    pub fn set_server_override(
        &self,
        id: ServerId,
        path: Option<&str>,
        en: bool,
    ) -> Result<(), String> {
        self.settings
            .set_lsp_server_override(id.id(), path, en)
            .map_err(|e| e.public_message())?;
        let _ = self.events_tx.send(LspRuntimeEvent::OverridesChanged);
        Ok(())
    }

    pub fn remove_managed_install(&self, id: ServerId) -> Result<(), String> {
        let dir = self.paths.server_dir(id);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
        }
        let _ = self.events_tx.send(LspRuntimeEvent::OverridesChanged);
        Ok(())
    }

    pub fn preferred_lsp_for_path(&self, ws: &Path, file: &Path) -> Option<&'static ServerSpec> {
        let live = self.live_servers_sync();
        servers_for_path(file)
            .into_iter()
            .filter(|s| matches!(s.kind, ToolKind::Lsp | ToolKind::Both))
            .min_by_key(|s| -> u8 {
                let (c, en) = self.server_override(s.id);
                let cp = c.as_deref().map(Path::new);
                if live.iter().any(|i| i.key == ServerKey::new(ws, s.id)) {
                    0
                } else if en && resolve_binary(s.id, Some(&self.paths), cp).is_some() {
                    1
                } else {
                    2 + u8::from(!en)
                }
            })
    }

    pub fn live_servers_sync(&self) -> Vec<LiveServerInfo> {
        if tokio::runtime::Handle::try_current().is_ok() {
            Vec::new()
        } else {
            self.tokio.block_on(self.manager.live_servers())
        }
    }

    pub fn server_status_for(&self, ws: Option<&Path>, id: ServerId) -> LspCatalogEntry {
        let key = ws.map(|r| ServerKey::new(r, id));
        let info = key
            .as_ref()
            .and_then(|k| self.live_servers_sync().into_iter().find(|e| e.key == *k));
        let starting = key
            .as_ref()
            .is_some_and(|k| lock(&self.starting).contains(k));
        let (custom_path, enabled) = self.server_override(id);
        let p = &self.paths;
        LspCatalogEntry {
            spec: spec_for(id),
            installed_path: resolve_binary(id, Some(p), custom_path.as_deref().map(Path::new)),
            managed_installed: p.managed_binary_candidates(id).iter().any(|x| x.is_file()),
            custom_path,
            enabled,
            running: info.is_some(),
            starting,
            rss_bytes: info.and_then(|i| i.rss_bytes),
            download: lock(&self.downloads).get(&id).map(|(st, _)| st.clone()),
        }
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
        for (_, c) in lock(&self.downloads).values() {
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
        if !lock(&self.starting).insert(key.clone()) && !stop_first {
            return;
        }
        let _ = self
            .events_tx
            .send(LspRuntimeEvent::ServerStarting(key.clone()));
        let (mgr, st) = (Arc::clone(&self.manager), Arc::clone(&self.starting));
        let (ev_tx, toast_tx) = (self.events_tx.clone(), self.backend_events.clone());
        self.tokio.spawn(async move {
            if stop_first {
                let _ = mgr.stop_server(&ws, id).await;
            }
            let res = mgr.ensure_server(&ws, id, mode, user).await;
            lock(&st).remove(&key);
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
        lock(&self.starting).remove(&ServerKey::new(&ws, id));
        let mgr = Arc::clone(&self.manager);
        self.tokio
            .spawn(async move { drop(mgr.stop_server(&ws, id).await) });
    }

    pub async fn run_linters_on_save(&self, pid: Option<&str>, ws: &Path, file: &Path) {
        if !self.mode_for_project(pid).allows_lint() {
            return;
        }
        let (d, runner) = (self.manager.diagnostics(), self.manager.lint_runner());
        for s in servers_for_path(file) {
            let (custom, enabled) = self.server_override(s.id);
            if !matches!(s.kind, ToolKind::Linter | ToolKind::Both) || !enabled {
                continue;
            }
            let cp = custom.as_deref().map(Path::new);
            match runner
                .run_on_save(s.id, ws, file, Some(&self.paths), cp, d)
                .await
            {
                Ok(_) => drop(self.events_tx.send(LspRuntimeEvent::LintUpdated(
                    ws.into(),
                    s.id,
                    d.revision(),
                ))),
                Err(e) if !matches!(e, LspError::BinaryNotFound { .. } | LspError::Cancelled) => {
                    tracing::debug!(tool = s.id.id(), %e, "on-save linter failed");
                }
                Err(_) => {}
            }
        }
    }

    pub fn start_download(self: &Arc<Self>, spec: LspDownloadSpec) -> Result<(), String> {
        let cancel = Arc::new(AtomicBool::new(false));
        let mut map = lock(&self.downloads);
        if map.get(&spec.server_id).is_some_and(|(s, _)| s.downloading) {
            return Err("Download already in progress.".into());
        }
        let dl = LspDownloadState {
            downloading: true,
            progress: None,
            error: None,
        };
        map.insert(spec.server_id, (dl, Arc::clone(&cancel)));
        drop(map);
        let (rt, id) = (Arc::clone(self), spec.server_id);
        self.tokio.spawn_blocking(move || {
            let ev = rt.events_tx.clone();
            let res = download_and_install(&spec, &rt.paths, &cancel, |p| {
                if let Some((st, _)) = lock(&rt.downloads).get_mut(&id) {
                    st.progress = Some(p.clone());
                }
                let _ = ev.send(LspRuntimeEvent::DownloadProgress(id, p));
            })
            .map_err(|err| err.to_string());
            if let Some((st, _)) = lock(&rt.downloads).get_mut(&id) {
                (st.downloading, st.error) = (false, res.as_ref().err().cloned());
            }
            let _ = ev.send(LspRuntimeEvent::DownloadFinished(id, res));
        });
        Ok(())
    }

    pub fn cancel_download(&self, server_id: ServerId) {
        if let Some((_, cancel)) = lock(&self.downloads).get(&server_id) {
            cancel.store(true, Ordering::Release);
        }
    }
}

impl super::BackendRuntime {
    pub fn lsp(&self) -> &Arc<LspRuntime> {
        &self.inner.lsp
    }
}

pub fn filter_diagnostics(
    items: Vec<StoredDiagnostic>,
    sev: ProblemSeverityFilter,
    scope: ProblemScopeFilter,
    cur: Option<&str>,
) -> Vec<StoredDiagnostic> {
    let want = match sev {
        ProblemSeverityFilter::All => None,
        ProblemSeverityFilter::Errors => Some(DiagnosticSeverity::ERROR),
        ProblemSeverityFilter::Warnings => Some(DiagnosticSeverity::WARNING),
    };
    items
        .into_iter()
        .filter(|i| {
            want.is_none_or(|w| i.diagnostic.severity.unwrap_or(DiagnosticSeverity::ERROR) == w)
                && (scope == ProblemScopeFilter::Workspace || cur.is_some_and(|k| i.uri_key == k))
        })
        .take(MAX_PROBLEMS_ROWS)
        .collect()
}

pub fn resolve_problem_resource(roots: &[(String, PathBuf)], uri: &Uri) -> Option<ResourceRef> {
    let (target_key, target_path) = (canonical_uri_key(uri), uri_to_path(uri).ok());
    roots.iter().find_map(|(root_id, root_path)| {
        let prefix = canonical_uri_key(&path_to_uri(root_path).ok()?);
        let rest = target_key
            .strip_prefix(prefix.trim_end_matches('/'))?
            .strip_prefix('/')?;
        let rel = target_path
            .as_ref()
            .and_then(|p| p.strip_prefix(root_path).ok())
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|| rest.replace("%20", " "));
        Some(ResourceRef {
            root_id: root_id.clone(),
            relative_path: rel,
        })
    })
}

pub fn parse_lsp_mode(raw: &str) -> LspActivationMode {
    match raw {
        "off" => LspActivationMode::Off,
        "lintOnly" => LspActivationMode::LintOnly,
        "auto" => LspActivationMode::Auto,
        _ => LspActivationMode::OnDemand,
    }
}

pub fn classify_lsp_event(ev: &LspRuntimeEvent) -> (bool, bool) {
    (
        matches!(
            ev,
            LspRuntimeEvent::Lsp(_)
                | LspRuntimeEvent::LintUpdated(..)
                | LspRuntimeEvent::ServerError(..)
        ),
        matches!(ev, LspRuntimeEvent::Lsp(LspEvent::ServerStarted { .. })),
    )
}

fn load_manager_overrides(settings: &SettingsStore) -> HashMap<ServerId, ServerOverride> {
    settings
        .lsp_server_overrides()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(id_str, (path, en))| {
            let id = en.then(|| sage_lsp::server_by_id(&id_str))??;
            let program = PathBuf::from(path?);
            let args = spec_for(id).lsp_args.iter().map(OsString::from).collect();
            Some((
                id,
                ServerOverride {
                    program,
                    args,
                    init_options: None,
                },
            ))
        })
        .collect()
}
