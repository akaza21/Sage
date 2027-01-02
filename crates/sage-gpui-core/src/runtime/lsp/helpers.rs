use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lsp_types::{DiagnosticSeverity, FileChangeType, Uri};
use sage_core::sync::lock;
use sage_lsp::uri::workspace_root_key;
use sage_lsp::{
    DiagnosticSource, LspActivationMode, LspDownloadProgress, LspEvent, LspManager, LspPaths,
    ServerId, ServerKey, StoredDiagnostic, canonical_uri_key, check_program, path_to_uri_in_roots,
    uri_to_path_in_roots,
};
use sage_repo_state::{FileChange, FilesOnDisk};
use tokio::sync::broadcast::{self, error::RecvError};

use super::super::{BackendEvent, RuntimeEvent};
use super::MAX_PROBLEMS_ROWS;
use super::snapshot::{
    LspUiSnapshot, ProbeGate, StartError, collect_installed_map, record_workspace_mode,
    update_snapshot,
};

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
    runtime_events: &broadcast::Sender<RuntimeEvent>,
    shutting_down: &Arc<AtomicBool>,
    tokio: &tokio::runtime::Handle,
) {
    let (mgr, snap, tx, toast_tx, stop) = (
        Arc::clone(manager),
        Arc::clone(snapshot),
        events_tx.clone(),
        runtime_events.clone(),
        Arc::clone(shutting_down),
    );
    let mut rx = mgr.subscribe();
    tokio.spawn(async move {
        loop {
            if stop.load(Ordering::Acquire) {
                break;
            }
            let has_live = !lock(&snap).live_servers.is_empty();
            tokio::select! {
                ev = rx.recv() => match ev {
                    Ok(ev) => {
                        match &ev {
                            LspEvent::ServerStarted { key } | LspEvent::ServerStopped { key } => {
                                let live = mgr.live_servers().await;
                                update_snapshot(&snap, |s| {
                                    s.starting.remove(key);
                                    s.start_errors.remove(key);
                                    s.live_servers = live;
                                });
                            }
                            LspEvent::ServerError { key, message } => {
                                let _ = toast_tx.send(RuntimeEvent::Local(BackendEvent::Toast {
                                    message: message.clone(),
                                    is_error: true,
                                }));
                                let _ = tx.send(LspRuntimeEvent::ServerError(
                                    key.clone(),
                                    message.clone(),
                                ));
                            }
                            LspEvent::ServerNotStarted { key, reason, is_program_unusable } => {
                                let error = StartError {
                                    reason: reason.clone(),
                                    is_program_unusable: *is_program_unusable,
                                };
                                update_snapshot(&snap, |s| {
                                    s.start_errors.insert(key.clone(), error);
                                });
                            }
                            LspEvent::DiagnosticsUpdated { .. } => {}
                        }
                        let _ = tx.send(LspRuntimeEvent::Lsp(ev));
                    }
                    Err(RecvError::Lagged(_)) => {
                        let live = mgr.live_servers().await;
                        update_snapshot(&snap, |s| s.live_servers = live);
                        let _ = tx.send(LspRuntimeEvent::OverridesChanged);
                    }
                    Err(RecvError::Closed) => break,
                },
                () = async {
                    if has_live {
                        tokio::time::sleep(RSS_REFRESH_INTERVAL).await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {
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

pub(super) fn spawn_files_on_disk_loop(
    manager: &Arc<LspManager>,
    mut files_on_disk: broadcast::Receiver<FilesOnDisk>,
    tokio: &tokio::runtime::Handle,
) {
    let manager = Arc::clone(manager);
    tokio.spawn(async move {
        loop {
            match files_on_disk.recv().await {
                Ok(told) => {
                    let how = |change| match change {
                        FileChange::Created => FileChangeType::CREATED,
                        FileChange::Changed => FileChangeType::CHANGED,
                        FileChange::Deleted => FileChangeType::DELETED,
                    };
                    let files = told.files.into_iter().map(|(p, c)| (p, how(c)));
                    let files: Vec<_> = files.collect();
                    manager.files_changed(&told.root, &files).await;
                }
                Err(RecvError::Lagged(_)) => {
                    for server in manager.live_servers().await {
                        let root = server.key.workspace_root;
                        let whole = [(root.clone(), FileChangeType::CHANGED)];
                        manager.files_changed(&root, &whole).await;
                    }
                }
                Err(RecvError::Closed) => break,
            }
        }
    });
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
    let root_refs: Vec<&Path> = roots.iter().map(|(_, p)| p.as_path()).collect();
    let (target_key, target_path) = (
        canonical_uri_key(uri),
        uri_to_path_in_roots(uri, &root_refs).ok(),
    );
    roots.iter().find_map(|(root_id, root_path)| {
        let prefix =
            canonical_uri_key(&path_to_uri_in_roots(root_path, &[root_path.as_path()]).ok()?);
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

pub fn classify_lsp_event(
    ev: &LspRuntimeEvent,
    started: &mut Vec<ServerKey>,
    stopped: &mut Vec<ServerKey>,
) -> (bool, bool) {
    let sync = matches!(
        ev,
        LspRuntimeEvent::Lsp(_)
            | LspRuntimeEvent::LintUpdated(..)
            | LspRuntimeEvent::ServerError(..)
            | LspRuntimeEvent::DownloadProgress(..)
            | LspRuntimeEvent::DownloadFinished(..)
            | LspRuntimeEvent::OverridesChanged
    );
    let mut syms = false;
    match ev {
        LspRuntimeEvent::Lsp(LspEvent::ServerStarted { key }) => {
            syms = true;
            started.push(key.clone());
        }
        LspRuntimeEvent::Lsp(
            LspEvent::ServerStopped { key } | LspEvent::ServerError { key, .. },
        )
        | LspRuntimeEvent::ServerError(key, _) => stopped.push(key.clone()),
        _ => {}
    }
    (sync, syms)
}

pub(super) fn sync_mode_impl(
    mgr: &Arc<LspManager>,
    snap: &Arc<Mutex<Arc<LspUiSnapshot>>>,
    modes: &Mutex<HashMap<String, LspActivationMode>>,
    tx: &broadcast::Sender<LspRuntimeEvent>,
    tokio: &tokio::runtime::Handle,
    ws: &Path,
    mode: LspActivationMode,
) {
    let Some(prev) = record_workspace_mode(modes, ws, mode) else {
        return;
    };
    let ws_key = workspace_root_key(ws);
    if mode == LspActivationMode::Off {
        mgr.clear_workspace_opt_ins_and_diagnostics(ws);
        update_snapshot(snap, |s| {
            s.project_opt_ins.retain(|k| k.workspace_key != ws_key)
        });
        let live: Vec<_> = lock(snap)
            .live_servers
            .iter()
            .filter(|i| i.key.workspace_key == ws_key)
            .map(|i| i.key.clone())
            .collect();
        for key in live {
            update_snapshot(snap, |s| {
                s.starting.remove(&key);
            });
            let mgr = Arc::clone(mgr);
            let k = key.clone();
            tokio.spawn(async move {
                drop(mgr.stop_server(&k.workspace_root, k.server_id).await);
            });
        }
        let _ = tx.send(LspRuntimeEvent::OverridesChanged);
    } else if mode == LspActivationMode::OnDemand && prev.is_some() {
        let live = lock(snap).live_servers.clone();
        for &id in ServerId::ALL {
            if !mgr.can_run_linter(ws, id, mode) {
                mgr.diagnostics()
                    .clear_source_for_workspace(ws, DiagnosticSource::Lint(id));
            }
            let k = ServerKey::new(ws, id);
            if !live.iter().any(|s| s.key == k) {
                mgr.diagnostics()
                    .clear_source_for_workspace(ws, DiagnosticSource::Lsp(id));
            }
        }
        let _ = tx.send(LspRuntimeEvent::OverridesChanged);
    }
}

pub(super) fn spawn_refresh_installed(
    paths: &LspPaths,
    snap: &Arc<Mutex<Arc<LspUiSnapshot>>>,
    gate: &Arc<ProbeGate>,
    tx: &broadcast::Sender<LspRuntimeEvent>,
    tokio: &tokio::runtime::Handle,
    checked: Option<ServerKey>,
    force: bool,
) {
    if !gate.try_begin(&checked, force) {
        return;
    }
    let (paths, snap, gate, tx) = (
        paths.clone(),
        Arc::clone(snap),
        Arc::clone(gate),
        tx.clone(),
    );
    let handle = tokio.clone();
    tokio.spawn_blocking(move || {
        let overrides = lock(&snap).overrides.clone();
        let next = collect_installed_map(&paths, &overrides);
        let program = |map: &HashMap<_, (Option<PathBuf>, bool)>| {
            map.get(&ServerId::RustAnalyzer)
                .and_then(|(program, _)| program.clone())
        };
        let unusable = checked.as_ref().and_then(|key| {
            let program = program(&next)?;
            let check = check_program(&program, &key.workspace_root);
            handle.block_on(check).err().map(|err| err.to_string())
        });
        let mut changed = false;
        update_snapshot(&snap, |s| {
            let mut errors = s.rust_analyzer_errors.clone();
            if program(&s.installed) != program(&next) {
                errors.clear();
            }
            if let Some(key) = &checked {
                errors.remove(key);
                errors.extend(unusable.map(|reason| (key.clone(), reason)));
            }
            changed = s.installed != next || s.rust_analyzer_errors != errors;
            (s.installed, s.rust_analyzer_errors) = (next, errors);
        });
        gate.finish(checked);
        if changed {
            let _ = tx.send(LspRuntimeEvent::OverridesChanged);
        }
    });
}
