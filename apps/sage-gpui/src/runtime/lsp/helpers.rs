use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lsp_types::{DiagnosticSeverity, Uri};
use sage_core::sync::lock;
use sage_lsp::catalog::archive_format_for_url;
use sage_lsp::{
    ArchiveFormat, LspDownloadProgress, LspEvent, LspManager, ServerId, ServerKey,
    StoredDiagnostic, canonical_uri_key, path_to_uri, uri_to_path,
};
use tokio::sync::broadcast::{self, error::RecvError};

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
    shutting_down: &Arc<AtomicBool>,
    tokio: &tokio::runtime::Handle,
) {
    let (mgr, snap, tx, stop) = (
        Arc::clone(manager),
        Arc::clone(snapshot),
        events_tx.clone(),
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
                        if let LspEvent::ServerStarted { key } | LspEvent::ServerStopped { key } = &ev {
                            let live = mgr.live_servers().await;
                            update_snapshot(&snap, |s| {
                                s.starting.remove(key);
                                s.live_servers = live;
                            });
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
