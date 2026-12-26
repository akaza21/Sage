use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lsp_types::{DiagnosticSeverity, Uri};
use sage_core::sync::lock;
use sage_lsp::catalog::archive_format_for_url;
use sage_lsp::{
    ArchiveFormat, LspActivationMode, LspDownloadProgress, LspEvent, LspManager, LspPaths,
    ServerId, ServerKey, StoredDiagnostic, canonical_uri_key, path_to_uri, uri_to_path,
};
use tokio::sync::broadcast::{self, error::RecvError};

use super::super::BackendEvent;
use super::MAX_PROBLEMS_ROWS;
use super::snapshot::{LspUiSnapshot, update_snapshot};

const RSS_REFRESH_INTERVAL: Duration = Duration::from_secs(3);

#[derive(Debug, Clone)]
pub enum LspRuntimeEvent {
    Lsp(LspEvent),
    LintUpdated(PathBuf, ServerId, u64),
    ServerStarting(ServerKey),
    ServerError(ServerKey, String),
    DownloadProgress(ServerId, LspDownloadProgress),
    DownloadFinished(ServerId, Result<PathBuf, String>),
    OverridesChanged,
    StatsUpdated,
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

pub(super) fn spawn_manager_event_loop(
    manager: &Arc<LspManager>,
    snapshot: &Arc<Mutex<Arc<LspUiSnapshot>>>,
    events_tx: &broadcast::Sender<LspRuntimeEvent>,
    backend_events: &broadcast::Sender<BackendEvent>,
    shutting_down: &Arc<AtomicBool>,
    tokio: &tokio::runtime::Handle,
) {
    let (mgr, snap, tx, toast_tx, stop) = (
        Arc::clone(manager),
        Arc::clone(snapshot),
        events_tx.clone(),
        backend_events.clone(),
        Arc::clone(shutting_down),
    );
    let mut rx = mgr.subscribe();
    tokio.spawn(async move {
        let mut ticker = tokio::time::interval(RSS_REFRESH_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                ev = rx.recv() => match ev {
                    Ok(ev) => {
                        match &ev {
                            LspEvent::ServerStarted { key } | LspEvent::ServerStopped { key } => {
                                let live = mgr.live_servers().await;
                                update_snapshot(&snap, |s| {
                                    s.starting.remove(key);
                                    s.live_servers = live;
                                });
                            }
                            LspEvent::ServerError { key, message } => {
                                let _ = toast_tx.send(BackendEvent::Toast {
                                    message: message.clone(),
                                    is_error: true,
                                });
                                let _ = tx.send(LspRuntimeEvent::ServerError(
                                    key.clone(),
                                    message.clone(),
                                ));
                            }
                            LspEvent::DiagnosticsUpdated { .. } => {}
                        }
                        let _ = tx.send(LspRuntimeEvent::Lsp(ev));
                    }
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => break,
                },
                _ = ticker.tick() => {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    if !lock(&snap).live_servers.is_empty() {
                        let live = mgr.live_servers().await;
                        update_snapshot(&snap, |s| s.live_servers = live);
                        let _ = tx.send(LspRuntimeEvent::StatsUpdated);
                    }
                }
            }
        }
    });
}

#[expect(
    clippy::too_many_arguments,
    reason = "install helper coordinates snapshot, cancellation, paths, and event channels"
)]
pub(super) fn run_install_blocking(
    id: ServerId,
    paths: &LspPaths,
    cancel: &Arc<AtomicBool>,
    snapshot: &Arc<Mutex<Arc<LspUiSnapshot>>>,
    downloads: &Mutex<HashMap<ServerId, Arc<AtomicBool>>>,
    events_tx: &broadcast::Sender<LspRuntimeEvent>,
    custom_path: Option<&str>,
    work: impl FnOnce(
        &LspPaths,
        &Arc<AtomicBool>,
        &mut dyn FnMut(LspDownloadProgress),
    ) -> sage_lsp::Result<PathBuf>,
) {
    let mut emit = |p: LspDownloadProgress| {
        update_snapshot(snapshot, |s| {
            if let Some(st) = s.downloads.get_mut(&id) {
                st.progress = Some(p.clone());
            }
        });
        let _ = events_tx.send(LspRuntimeEvent::DownloadProgress(id, p));
    };
    let res = work(paths, cancel, &mut emit).map_err(|err| err.to_string());
    let installed = super::snapshot::resolve_installed_pair(id, paths, custom_path);
    update_snapshot(snapshot, |s| {
        s.installed.insert(id, installed);
        if let Some(st) = s.downloads.get_mut(&id) {
            (st.downloading, st.error) = (false, res.as_ref().err().cloned());
        }
    });
    lock(downloads).remove(&id);
    let _ = events_tx.send(LspRuntimeEvent::DownloadFinished(id, res));
}

pub(super) async fn stop_all_for_server(mgr: &LspManager, id: ServerId) {
    let live = mgr.live_servers().await;
    for info in live {
        if info.key.server_id == id {
            let _ = mgr.stop_server(&info.key.workspace_root, id).await;
        }
    }
}

pub(super) fn stop_server_id_blocking(
    tokio: &tokio::runtime::Handle,
    mgr: &Arc<LspManager>,
    id: ServerId,
    timeout: Duration,
) {
    let (h, m) = (tokio.clone(), Arc::clone(mgr));
    let _ = std::thread::spawn(move || {
        h.block_on(async {
            let _ = tokio::time::timeout(timeout, stop_all_for_server(&m, id)).await;
        })
    })
    .join();
}

pub(super) async fn run_linters_for_file(
    mgr: &LspManager,
    paths: &LspPaths,
    overrides: &std::collections::HashMap<ServerId, (Option<String>, bool)>,
    mode: LspActivationMode,
    ws: &Path,
    file: &Path,
    tx: &broadcast::Sender<LspRuntimeEvent>,
) {
    if mode == LspActivationMode::Off {
        return;
    }
    let (d, runner) = (mgr.diagnostics(), mgr.lint_runner());
    for s in sage_lsp::servers_for_path(file) {
        if !mgr.can_run_linter(ws, s.id, mode) {
            continue;
        }
        let cp = overrides.get(&s.id).and_then(|(p, _)| p.as_deref());
        match runner
            .run_on_save(s.id, ws, file, Some(paths), cp.map(Path::new), d)
            .await
        {
            Ok(_) => drop(tx.send(LspRuntimeEvent::LintUpdated(ws.into(), s.id, d.revision()))),
            Err(e)
                if !matches!(
                    e,
                    sage_lsp::LspError::BinaryNotFound { .. } | sage_lsp::LspError::Cancelled
                ) =>
            {
                tracing::debug!(tool = s.id.id(), %e, "on-save linter failed");
            }
            Err(_) => {}
        }
    }
}

pub(super) fn detect_archive_format(url: &str, fallback: ArchiveFormat) -> ArchiveFormat {
    let lower = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .to_ascii_lowercase();
    if lower.ends_with(".zip")
        || lower.ends_with(".tar.gz")
        || lower.ends_with(".tgz")
        || lower.ends_with(".gz")
        || lower.ends_with(".exe")
    {
        archive_format_for_url(url)
    } else {
        fallback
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

pub fn resolve_problem_resource(
    roots: &[(String, PathBuf)],
    uri: &Uri,
) -> Option<sage_domain::resource::ResourceRef> {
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
        Some(sage_domain::resource::ResourceRef {
            root_id: root_id.clone(),
            relative_path: rel,
        })
    })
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
