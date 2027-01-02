//! Shared LSP problem-row construction, workspace root lookup, and LSP broadcast watcher
//! used by both the Problems panel (`terminal`) and code editor tabs (`editor`).

use std::path::PathBuf;

use gpui::{Context, Task};
use sage_domain::resource::ResourceRef;
use sage_lsp::{DiagnosticSource, ServerKey, StoredDiagnostic};

use crate::runtime::{
    BackendRuntime, ProblemScopeFilter, ProblemSeverityFilter, classify_lsp_event,
    filter_diagnostics, resolve_problem_resource,
};
use crate::state::WorkbenchState;

pub struct ProblemRow {
    pub stored: StoredDiagnostic,
    pub display_path: String,
    pub resource: Option<ResourceRef>,
    pub line: usize,
    pub col: usize,
    pub source_label: &'static str,
}

pub const NO_REMOTE_LANGUAGE_TOOLS: &str = "Language tools do not work on remote projects yet.";

pub fn workspace_roots_for_state(st: &WorkbenchState, pid: &str) -> Vec<(String, PathBuf)> {
    if st.active_host_id().is_remote() || st.runtime.host_for_project(pid).is_remote() {
        return Vec::new();
    }
    st.repositories
        .roots
        .iter()
        .filter_map(|r| {
            st.runtime
                .project_root_path(pid, &r.root_id)
                .map(|p| (r.root_id.clone(), p))
        })
        .collect()
}

pub fn build_problem_rows(
    st: &WorkbenchState,
    pid: Option<&str>,
    cur_uri_key: Option<&str>,
    sev: ProblemSeverityFilter,
    scope: ProblemScopeFilter,
) -> Vec<ProblemRow> {
    if st.active_host_id().is_remote() {
        return Vec::new();
    }
    let roots = pid
        .map(|p| workspace_roots_for_state(st, p))
        .unwrap_or_default();
    let store = st.runtime.lsp().diagnostics();
    let all: Vec<_> = roots
        .iter()
        .flat_map(|(_, r)| store.workspace_diagnostics(r))
        .collect();
    filter_diagnostics(all, sev, scope, cur_uri_key)
        .into_iter()
        .map(|stored| {
            let resource = resolve_problem_resource(&roots, &stored.uri);
            let display_path = resource
                .as_ref()
                .map(|r| st.disambiguated_resource_path(r))
                .unwrap_or_else(|| stored.uri.as_str().to_owned());
            let line = stored.diagnostic.range.start.line as usize + 1;
            let col = stored.diagnostic.range.start.character as usize + 1;
            let source_label = match stored.source {
                DiagnosticSource::Lsp(id) | DiagnosticSource::Lint(id) => id.id(),
            };
            ProblemRow {
                stored,
                display_path,
                resource,
                line,
                col,
                source_label,
            }
        })
        .collect()
}

pub fn spawn_lsp_watcher<T: 'static>(
    rt: BackendRuntime,
    cx: &mut Context<T>,
    on_event: impl Fn(&mut T, bool, &[ServerKey], &[ServerKey], &mut Context<T>) + 'static,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        let mut rx = rt.lsp().subscribe();
        loop {
            let mut started = Vec::new();
            let mut stopped = Vec::new();
            let (mut sync, mut syms) = match rx.recv().await {
                Ok(ev) => classify_lsp_event(&ev, &mut started, &mut stopped),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    started.extend(rt.lsp().live_servers_sync().into_iter().map(|i| i.key));
                    (true, true)
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            };
            loop {
                match rx.try_recv() {
                    Ok(more) => {
                        let (s, y) = classify_lsp_event(&more, &mut started, &mut stopped);
                        sync |= s;
                        syms |= y;
                    }
                    Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {
                        sync = true;
                        syms = true;
                        started.extend(rt.lsp().live_servers_sync().into_iter().map(|i| i.key));
                    }
                    Err(_) => break,
                }
            }
            if sync
                && this
                    .update(cx, |v, cx| on_event(v, syms, &started, &stopped, cx))
                    .is_err()
            {
                break;
            }
        }
    })
}
