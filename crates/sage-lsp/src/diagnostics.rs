use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

use lsp_types::{Diagnostic, DiagnosticSeverity, Uri};
use serde::{Deserialize, Serialize};

use crate::catalog::ServerId;
use crate::uri::{canonical_uri_key, normalize_uri, workspace_root_key};

pub const MAX_DIAGNOSTICS_PER_FILE: usize = 500;
pub const MAX_DIAGNOSTICS_PER_WORKSPACE: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
pub enum DiagnosticSource {
    Lsp(ServerId),
    Lint(ServerId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredDiagnostic {
    pub uri: Uri,
    pub uri_key: String,
    pub source: DiagnosticSource,
    pub diagnostic: Diagnostic,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticCounts {
    pub errors: usize,
    pub warnings: usize,
    pub infos: usize,
    pub hints: usize,
    pub revision: u64,
}

type FileSources = HashMap<DiagnosticSource, (Uri, Vec<Diagnostic>)>;
type WorkspaceFiles = HashMap<String, FileSources>;

#[derive(Default)]
struct StoreInner {
    revision: u64,
    workspaces: HashMap<String, WorkspaceFiles>,
}

#[derive(Default)]
pub struct DiagnosticsStore {
    inner: Mutex<StoreInner>,
}

impl DiagnosticsStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn revision(&self) -> u64 {
        sage_core::sync::lock(&self.inner).revision
    }

    pub fn replace_file_diagnostics(
        &self,
        workspace_root: &Path,
        uri: &Uri,
        source: DiagnosticSource,
        mut diagnostics: Vec<Diagnostic>,
    ) -> u64 {
        let ws_key = workspace_root_key(workspace_root);
        let norm_uri = normalize_uri(uri).unwrap_or_else(|_| uri.clone());
        let uri_key = canonical_uri_key(&norm_uri);

        sort_diagnostics(&mut diagnostics);
        if diagnostics.len() > MAX_DIAGNOSTICS_PER_FILE {
            diagnostics.truncate(MAX_DIAGNOSTICS_PER_FILE);
        }

        let mut inner = sage_core::sync::lock(&self.inner);
        inner.revision = inner.revision.saturating_add(1);
        let rev = inner.revision;

        let files = inner.workspaces.entry(ws_key).or_default();
        if diagnostics.is_empty() {
            if let Some(sources) = files.get_mut(&uri_key) {
                sources.remove(&source);
                if sources.is_empty() {
                    files.remove(&uri_key);
                }
            }
        } else {
            let sources = files.entry(uri_key).or_default();
            sources.insert(source, (norm_uri, diagnostics));
        }
        rev
    }

    pub fn replace_workspace_source_diagnostics(
        &self,
        workspace_root: &Path,
        source: DiagnosticSource,
        items: Vec<(Uri, Diagnostic)>,
    ) -> u64 {
        let ws_key = workspace_root_key(workspace_root);
        let mut grouped: HashMap<String, (Uri, Vec<Diagnostic>)> = HashMap::new();
        for (uri, diag) in items {
            let norm_uri = normalize_uri(&uri).unwrap_or(uri);
            let uri_key = canonical_uri_key(&norm_uri);
            grouped
                .entry(uri_key)
                .or_insert_with(|| (norm_uri, Vec::new()))
                .1
                .push(diag);
        }

        let mut inner = sage_core::sync::lock(&self.inner);
        inner.revision = inner.revision.saturating_add(1);
        let rev = inner.revision;

        let files = inner.workspaces.entry(ws_key).or_default();
        files.retain(|_, sources| {
            sources.remove(&source);
            !sources.is_empty()
        });

        for (uri_key, (norm_uri, mut diags)) in grouped {
            sort_diagnostics(&mut diags);
            diags.truncate(MAX_DIAGNOSTICS_PER_FILE);
            files
                .entry(uri_key)
                .or_default()
                .insert(source, (norm_uri, diags));
        }
        rev
    }

    pub fn clear_source_for_file(
        &self,
        workspace_root: &Path,
        uri: &Uri,
        source: DiagnosticSource,
    ) -> u64 {
        self.replace_file_diagnostics(workspace_root, uri, source, Vec::new())
    }

    pub fn clear_source_for_workspace(
        &self,
        workspace_root: &Path,
        source: DiagnosticSource,
    ) -> u64 {
        let ws_key = workspace_root_key(workspace_root);
        let mut inner = sage_core::sync::lock(&self.inner);
        inner.revision = inner.revision.saturating_add(1);
        let rev = inner.revision;
        if let Some(files) = inner.workspaces.get_mut(&ws_key) {
            files.retain(|_, sources| {
                sources.remove(&source);
                !sources.is_empty()
            });
        }
        rev
    }

    pub fn file_diagnostics(&self, workspace_root: &Path, uri: &Uri) -> Vec<StoredDiagnostic> {
        let ws_key = workspace_root_key(workspace_root);
        let uri_key = canonical_uri_key(uri);
        let inner = sage_core::sync::lock(&self.inner);
        let Some(sources) = inner.workspaces.get(&ws_key).and_then(|f| f.get(&uri_key)) else {
            return Vec::new();
        };
        let mut out = collect_file_diagnostics(&uri_key, sources);
        out.sort_by(compare_stored);
        out.truncate(MAX_DIAGNOSTICS_PER_FILE);
        out
    }

    pub fn workspace_diagnostics(&self, workspace_root: &Path) -> Vec<StoredDiagnostic> {
        let ws_key = workspace_root_key(workspace_root);
        let inner = sage_core::sync::lock(&self.inner);
        let Some(files) = inner.workspaces.get(&ws_key) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (uri_key, sources) in files {
            let mut per_file = collect_file_diagnostics(uri_key, sources);
            per_file.sort_by(compare_stored);
            per_file.truncate(MAX_DIAGNOSTICS_PER_FILE);
            out.extend(per_file);
        }
        out.sort_by(compare_stored);
        out.truncate(MAX_DIAGNOSTICS_PER_WORKSPACE);
        out
    }

    pub fn counts(&self, workspace_root: &Path) -> DiagnosticCounts {
        let ws_key = workspace_root_key(workspace_root);
        let inner = sage_core::sync::lock(&self.inner);
        let mut counts = DiagnosticCounts {
            revision: inner.revision,
            ..Default::default()
        };
        let Some(files) = inner.workspaces.get(&ws_key) else {
            return counts;
        };
        let mut all = Vec::new();
        for (uri_key, sources) in files {
            let mut per_file = collect_file_diagnostics(uri_key, sources);
            per_file.sort_by(compare_stored);
            per_file.truncate(MAX_DIAGNOSTICS_PER_FILE);
            all.extend(per_file);
        }
        all.sort_by(compare_stored);
        all.truncate(MAX_DIAGNOSTICS_PER_WORKSPACE);
        for item in all {
            match item.diagnostic.severity {
                Some(DiagnosticSeverity::ERROR) | None => counts.errors += 1,
                Some(DiagnosticSeverity::WARNING) => counts.warnings += 1,
                Some(DiagnosticSeverity::INFORMATION) => counts.infos += 1,
                Some(DiagnosticSeverity::HINT) => counts.hints += 1,
                _ => counts.infos += 1,
            }
        }
        counts
    }
}

fn collect_file_diagnostics(
    uri_key: &str,
    sources: &HashMap<DiagnosticSource, (Uri, Vec<Diagnostic>)>,
) -> Vec<StoredDiagnostic> {
    let mut out = Vec::new();
    for (&source, (uri, diags)) in sources {
        for diag in diags {
            out.push(StoredDiagnostic {
                uri: uri.clone(),
                uri_key: uri_key.to_owned(),
                source,
                diagnostic: diag.clone(),
            });
        }
    }
    out
}

fn severity_rank(sev: Option<DiagnosticSeverity>) -> u8 {
    match sev {
        Some(DiagnosticSeverity::ERROR) | None => 0,
        Some(DiagnosticSeverity::WARNING) => 1,
        Some(DiagnosticSeverity::INFORMATION) => 2,
        Some(DiagnosticSeverity::HINT) => 3,
        _ => 4,
    }
}

fn sort_diagnostics(diags: &mut [Diagnostic]) {
    diags.sort_by(|a, b| {
        severity_rank(a.severity)
            .cmp(&severity_rank(b.severity))
            .then_with(|| a.range.start.line.cmp(&b.range.start.line))
            .then_with(|| a.range.start.character.cmp(&b.range.start.character))
            .then_with(|| a.message.cmp(&b.message))
    });
}

fn compare_stored(a: &StoredDiagnostic, b: &StoredDiagnostic) -> Ordering {
    severity_rank(a.diagnostic.severity)
        .cmp(&severity_rank(b.diagnostic.severity))
        .then_with(|| a.uri_key.cmp(&b.uri_key))
        .then_with(|| {
            a.diagnostic
                .range
                .start
                .line
                .cmp(&b.diagnostic.range.start.line)
        })
        .then_with(|| {
            a.diagnostic
                .range
                .start
                .character
                .cmp(&b.diagnostic.range.start.character)
        })
        .then_with(|| a.source.cmp(&b.source))
        .then_with(|| a.diagnostic.message.cmp(&b.diagnostic.message))
}
