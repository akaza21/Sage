use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashMap, HashSet};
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

type FileSources = HashMap<DiagnosticSource, (Uri, Vec<Diagnostic>, u64)>;
type WorkspaceFiles = HashMap<String, FileSources>;

#[derive(Default)]
struct WorkspaceBucket {
    files: WorkspaceFiles,
    total: usize,
}

#[derive(Default)]
struct StoreInner {
    revision: u64,
    seq: u64,
    workspaces: HashMap<String, WorkspaceBucket>,
    open_files: HashMap<String, HashSet<String>>,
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

    pub fn set_file_open(&self, workspace_root: &Path, uri: &Uri, open: bool) {
        let ws_key = workspace_root_key(workspace_root);
        let uri_key = canonical_uri_key(uri);
        let mut inner = sage_core::sync::lock(&self.inner);
        if open {
            inner.open_files.entry(ws_key).or_default().insert(uri_key);
        } else if let Some(set) = inner.open_files.get_mut(&ws_key) {
            set.remove(&uri_key);
            if set.is_empty() {
                inner.open_files.remove(&ws_key);
            }
        }
    }

    pub fn stored_workspace_count(&self, workspace_root: &Path) -> usize {
        let ws_key = workspace_root_key(workspace_root);
        sage_core::sync::lock(&self.inner)
            .workspaces
            .get(&ws_key)
            .map_or(0, |b| b.total)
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
        diagnostics.truncate(MAX_DIAGNOSTICS_PER_FILE);

        let mut inner = sage_core::sync::lock(&self.inner);
        inner.revision = inner.revision.saturating_add(1);
        inner.seq = inner.seq.saturating_add(1);
        let (rev, seq) = (inner.revision, inner.seq);
        let StoreInner {
            workspaces,
            open_files,
            ..
        } = &mut *inner;
        let open_set = open_files.get(&ws_key);
        let bucket = workspaces.entry(ws_key.clone()).or_default();

        if diagnostics.is_empty() {
            if let Some(sources) = bucket.files.get_mut(&uri_key) {
                if let Some((_, old, _)) = sources.remove(&source) {
                    bucket.total = bucket.total.saturating_sub(old.len());
                }
                if sources.is_empty() {
                    bucket.files.remove(&uri_key);
                }
            }
            if bucket.files.is_empty() {
                workspaces.remove(&ws_key);
            }
        } else {
            let sources = bucket.files.entry(uri_key).or_default();
            let old_len = sources.get(&source).map_or(0, |(_, v, _)| v.len());
            bucket.total = bucket.total.saturating_sub(old_len) + diagnostics.len();
            sources.insert(source, (norm_uri, diagnostics, seq));
            if bucket.total > MAX_DIAGNOSTICS_PER_WORKSPACE {
                evict_workspace_overflow(bucket, open_set);
            }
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
        inner.seq = inner.seq.saturating_add(1);
        let (rev, seq) = (inner.revision, inner.seq);
        let StoreInner {
            workspaces,
            open_files,
            ..
        } = &mut *inner;
        let open_set = open_files.get(&ws_key);
        let bucket = workspaces.entry(ws_key.clone()).or_default();

        let mut removed_count = 0usize;
        bucket.files.retain(|_, sources| {
            if let Some((_, old, _)) = sources.remove(&source) {
                removed_count += old.len();
            }
            !sources.is_empty()
        });
        bucket.total = bucket.total.saturating_sub(removed_count);

        for (uri_key, (norm_uri, mut diags)) in grouped {
            sort_diagnostics(&mut diags);
            diags.truncate(MAX_DIAGNOSTICS_PER_FILE);
            if diags.is_empty() {
                continue;
            }
            bucket.total += diags.len();
            bucket
                .files
                .entry(uri_key)
                .or_default()
                .insert(source, (norm_uri, diags, seq));
        }
        if bucket.total > MAX_DIAGNOSTICS_PER_WORKSPACE {
            evict_workspace_overflow(bucket, open_set);
        }
        if bucket.files.is_empty() {
            workspaces.remove(&ws_key);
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
        if let Some(bucket) = inner.workspaces.get_mut(&ws_key) {
            let mut removed = 0usize;
            bucket.files.retain(|_, sources| {
                if let Some((_, old, _)) = sources.remove(&source) {
                    removed += old.len();
                }
                !sources.is_empty()
            });
            bucket.total = bucket.total.saturating_sub(removed);
            if bucket.files.is_empty() {
                inner.workspaces.remove(&ws_key);
            }
        }
        rev
    }

    pub fn file_diagnostics(&self, workspace_root: &Path, uri: &Uri) -> Vec<StoredDiagnostic> {
        let ws_key = workspace_root_key(workspace_root);
        let uri_key = canonical_uri_key(uri);
        let inner = sage_core::sync::lock(&self.inner);
        let Some(sources) = inner
            .workspaces
            .get(&ws_key)
            .and_then(|b| b.files.get(&uri_key))
        else {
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
        let Some(bucket) = inner.workspaces.get(&ws_key) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(bucket.total.min(MAX_DIAGNOSTICS_PER_WORKSPACE));
        for (uri_key, sources) in &bucket.files {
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
        let Some(bucket) = inner.workspaces.get(&ws_key) else {
            return counts;
        };
        for sources in bucket.files.values() {
            for (_, diags, _) in sources.values() {
                for diag in diags {
                    match diag.severity {
                        Some(DiagnosticSeverity::ERROR) | None => counts.errors += 1,
                        Some(DiagnosticSeverity::WARNING) => counts.warnings += 1,
                        Some(DiagnosticSeverity::INFORMATION) => counts.infos += 1,
                        Some(DiagnosticSeverity::HINT) => counts.hints += 1,
                        _ => counts.infos += 1,
                    }
                }
            }
        }
        counts
    }
}

#[derive(Clone, Eq, PartialEq)]
struct EvictCand {
    non_open: bool,
    tail_severity: u8,
    oldest_seq: Reverse<u64>,
    uri_key: String,
    source: DiagnosticSource,
}

impl Ord for EvictCand {
    fn cmp(&self, other: &Self) -> Ordering {
        self.non_open
            .cmp(&other.non_open)
            .then_with(|| self.tail_severity.cmp(&other.tail_severity))
            .then_with(|| self.oldest_seq.cmp(&other.oldest_seq))
            .then_with(|| self.uri_key.cmp(&other.uri_key))
            .then_with(|| self.source.cmp(&other.source))
    }
}

impl PartialOrd for EvictCand {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn evict_workspace_overflow(bucket: &mut WorkspaceBucket, open_files: Option<&HashSet<String>>) {
    let mut heap = BinaryHeap::new();
    for (uri_key, sources) in &bucket.files {
        let non_open = !open_files.is_some_and(|set| set.contains(uri_key));
        for (&source, (_, diags, seq)) in sources {
            if let Some(last) = diags.last() {
                heap.push(EvictCand {
                    non_open,
                    tail_severity: severity_rank(last.severity),
                    oldest_seq: Reverse(*seq),
                    uri_key: uri_key.clone(),
                    source,
                });
            }
        }
    }

    while bucket.total > MAX_DIAGNOSTICS_PER_WORKSPACE {
        let Some(mut cand) = heap.pop() else {
            break;
        };
        let Some(sources) = bucket.files.get_mut(&cand.uri_key) else {
            continue;
        };
        let remove_source = if let Some((_, diags, _)) = sources.get_mut(&cand.source) {
            if diags.pop().is_some() {
                bucket.total = bucket.total.saturating_sub(1);
            }
            if let Some(last) = diags.last() {
                cand.tail_severity = severity_rank(last.severity);
                heap.push(cand.clone());
                false
            } else {
                true
            }
        } else {
            false
        };
        if remove_source {
            sources.remove(&cand.source);
            if sources.is_empty() {
                bucket.files.remove(&cand.uri_key);
            }
        }
    }
}

fn collect_file_diagnostics(uri_key: &str, sources: &FileSources) -> Vec<StoredDiagnostic> {
    let mut out = Vec::new();
    for (&source, (uri, diags, _)) in sources {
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
