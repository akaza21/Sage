use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sage_core::sync::lock;
use sage_domain::resource::ResourceRef;
use sage_lsp::uri::workspace_root_key;
use sage_lsp::{
    DiagnosticCounts, DiagnosticsStore, InstallMethod, LiveServerInfo, LspActivationMode,
    LspDownloadProgress, LspPaths, ServerId, ServerKey, ServerOverride, ServerSpec, ToolKind,
    catalog, resolve_binary, servers_for_path, spec_for,
};
use sage_workbench_store::{EditorSettings, EditorValue, SettingsStore};

const MAX_EXTERNAL_DEFS: usize = 64;
const PROBE_PAUSE: Duration = Duration::from_secs(2);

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
    pub project_opted_in: bool,
    pub running: bool,
    pub starting: bool,
    pub start_error: Option<String>,
    pub is_program_unusable: bool,
    pub is_stand_in: bool,
    pub is_removing: bool,
    pub rss_bytes: Option<u64>,
    pub download: Option<LspDownloadState>,
}

impl LspCatalogEntry {
    pub fn is_missing(&self) -> bool {
        self.installed_path.is_none() || self.is_stand_in
    }

    pub fn is_installing(&self) -> bool {
        self.download.as_ref().is_some_and(|d| d.downloading)
    }

    pub fn install_percent(&self) -> Option<u64> {
        let progress = self.download.as_ref()?.progress.as_ref()?;
        let total = progress.total_bytes.filter(|total| *total > 0)?;
        Some((progress.bytes_downloaded.saturating_mul(100) / total).min(100))
    }

    pub fn offers_install(&self) -> bool {
        (self.is_missing() || self.is_program_unusable)
            && !self.running
            && !self.is_installing()
            && !self.is_removing
            && matches!(
                self.spec.install,
                InstallMethod::GithubReleaseArchive { .. }
            )
    }
}

#[derive(Debug, Clone)]
pub struct StartError {
    pub reason: String,
    pub is_program_unusable: bool,
}

#[derive(Debug, Clone, Default)]
pub struct LspUiSnapshot {
    pub live_servers: Vec<LiveServerInfo>,
    pub overrides: HashMap<ServerId, (Option<String>, bool)>,
    pub installed: HashMap<ServerId, (Option<PathBuf>, bool)>,
    pub starting: HashSet<ServerKey>,
    pub removing: HashSet<ServerId>,
    pub start_errors: HashMap<ServerKey, StartError>,
    pub rust_analyzer_errors: HashMap<ServerKey, String>,
    pub project_opt_ins: HashSet<ServerKey>,
    pub downloads: HashMap<ServerId, LspDownloadState>,
}

impl LspUiSnapshot {
    pub(super) fn set_installed(&mut self, id: ServerId, found: (Option<PathBuf>, bool)) {
        self.installed.insert(id, found);
        self.start_errors.retain(|key, _| key.server_id != id);
        if id == ServerId::RustAnalyzer {
            self.rust_analyzer_errors.clear();
        }
    }

    pub(super) fn from_startup(settings: &SettingsStore, paths: &LspPaths) -> Self {
        let mut overrides = HashMap::new();
        if let Ok(saved) = settings.lsp_server_overrides() {
            for (id_str, val) in saved {
                if let Some(id) = sage_lsp::server_by_id(&id_str) {
                    overrides.insert(id, val);
                }
            }
        }
        let mut installed = HashMap::new();
        for spec in catalog() {
            let custom = overrides.get(&spec.id).and_then(|(p, _)| p.as_deref());
            installed.insert(spec.id, resolve_installed_pair(spec.id, paths, custom));
        }
        Self {
            overrides,
            installed,
            ..Default::default()
        }
    }
}

pub(super) fn resolve_installed_pair(
    id: ServerId,
    paths: &LspPaths,
    custom_path: Option<&str>,
) -> (Option<PathBuf>, bool) {
    let installed_path = resolve_binary(id, Some(paths), custom_path.map(Path::new));
    let managed = paths
        .managed_binary_candidates(id)
        .iter()
        .any(|p| p.is_file());
    (installed_path, managed)
}

pub(super) fn rust_analyzer_key(project: Option<&Path>) -> ServerKey {
    let root = project.map_or_else(std::env::temp_dir, Path::to_path_buf);
    ServerKey::new(&root, ServerId::RustAnalyzer)
}

pub(super) fn collect_installed_map(
    paths: &LspPaths,
    overrides: &HashMap<ServerId, (Option<String>, bool)>,
) -> HashMap<ServerId, (Option<PathBuf>, bool)> {
    catalog()
        .iter()
        .map(|spec| {
            let custom = overrides.get(&spec.id).and_then(|(p, _)| p.as_deref());
            (spec.id, resolve_installed_pair(spec.id, paths, custom))
        })
        .collect()
}

#[derive(Default)]
pub(super) struct ProbeGate(Mutex<HashMap<Option<ServerKey>, Option<Instant>>>);

impl ProbeGate {
    pub(super) fn try_begin(&self, checked: &Option<ServerKey>, force: bool) -> bool {
        let mut done = lock(&self.0);
        done.retain(|_, at| at.is_none_or(|at| at.elapsed() < PROBE_PAUSE));
        match done.get(checked) {
            Some(Some(_)) if !force => false,
            Some(None) => false,
            _ => {
                done.insert(checked.clone(), None);
                true
            }
        }
    }

    pub(super) fn finish(&self, checked: Option<ServerKey>) {
        lock(&self.0).insert(checked, Some(Instant::now()));
    }
}

pub(super) fn record_workspace_mode(
    modes: &Mutex<HashMap<String, LspActivationMode>>,
    ws: &Path,
    mode: LspActivationMode,
) -> Option<Option<LspActivationMode>> {
    let key = workspace_root_key(ws);
    let mut map = lock(modes);
    let prev = map.get(&key).copied();
    if prev == Some(mode) {
        return None;
    }
    map.insert(key, mode);
    Some(prev)
}

pub(super) fn load_manager_overrides(
    settings: &SettingsStore,
) -> (HashMap<ServerId, ServerOverride>, HashSet<ServerId>) {
    let mut overrides = HashMap::new();
    let mut disabled = HashSet::new();
    for (id_str, (path, enabled)) in settings.lsp_server_overrides().unwrap_or_default() {
        let Some(id) = sage_lsp::server_by_id(&id_str) else {
            continue;
        };
        if !enabled {
            disabled.insert(id);
        }
        if let Some(path) = path {
            let args = spec_for(id).lsp_args.iter().map(OsString::from).collect();
            overrides.insert(
                id,
                ServerOverride {
                    program: PathBuf::from(path),
                    args,
                    init_options: None,
                },
            );
        }
    }
    (overrides, disabled)
}

pub(super) fn build_server_override(id: ServerId, path: Option<&str>) -> Option<ServerOverride> {
    let path = path.filter(|p| !p.trim().is_empty())?;
    let args = spec_for(id).lsp_args.iter().map(OsString::from).collect();
    Some(ServerOverride {
        program: PathBuf::from(path),
        args,
        init_options: None,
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

pub(super) fn parse_mode_from_editor_settings(settings: &EditorSettings) -> LspActivationMode {
    match settings.get("editor.lsp.mode") {
        Some(EditorValue::Text(raw)) => parse_lsp_mode(raw),
        _ => LspActivationMode::OnDemand,
    }
}

#[derive(Default)]
pub(super) struct DiagCountsCache {
    cached: Option<(u64, Vec<PathBuf>, DiagnosticCounts)>,
}

impl DiagCountsCache {
    pub(super) fn get_or_compute(
        &mut self,
        store: &DiagnosticsStore,
        roots: &[PathBuf],
    ) -> DiagnosticCounts {
        let rev = store.revision();
        if rev == 0 || roots.is_empty() {
            return DiagnosticCounts {
                revision: rev,
                ..Default::default()
            };
        }
        if let Some((cached_rev, cached_roots, counts)) = &self.cached
            && *cached_rev == rev
            && cached_roots.as_slice() == roots
        {
            return *counts;
        }
        let mut total = DiagnosticCounts {
            revision: rev,
            ..Default::default()
        };
        for root in roots {
            let c = store.counts(root);
            total.errors = total.errors.saturating_add(c.errors);
            total.warnings = total.warnings.saturating_add(c.warnings);
            total.infos = total.infos.saturating_add(c.infos);
            total.hints = total.hints.saturating_add(c.hints);
        }
        self.cached = Some((rev, roots.to_vec(), total));
        total
    }
}

#[derive(Default)]
pub(super) struct ReadOnlyDefRegistry {
    order: VecDeque<(String, ResourceRef)>,
    external_paths: HashMap<(String, ResourceRef), PathBuf>,
    read_only_keys: HashSet<(String, ResourceRef)>,
}

impl ReadOnlyDefRegistry {
    pub(super) fn register(&mut self, pid: String, res: ResourceRef, ext_path: Option<PathBuf>) {
        let key = (pid, res);
        if !self.read_only_keys.contains(&key) {
            while self.order.len() >= MAX_EXTERNAL_DEFS {
                if let Some(old) = self.order.pop_front() {
                    self.read_only_keys.remove(&old);
                    self.external_paths.remove(&old);
                }
            }
            self.order.push_back(key.clone());
            self.read_only_keys.insert(key.clone());
        }
        if let Some(p) = ext_path {
            self.external_paths.insert(key, p);
        }
    }

    pub(super) fn is_read_only(&self, pid: &str, res: &ResourceRef) -> bool {
        self.read_only_keys
            .iter()
            .any(|(p, r)| p == pid && r == res)
    }

    pub(super) fn external_path(&self, pid: &str, res: &ResourceRef) -> Option<PathBuf> {
        self.external_paths
            .iter()
            .find(|((p, r), _)| p == pid && r == res)
            .map(|(_, path)| path.clone())
    }
}

pub(super) fn update_snapshot(
    cell: &Mutex<Arc<LspUiSnapshot>>,
    f: impl FnOnce(&mut LspUiSnapshot),
) {
    let mut guard = lock(cell);
    let mut next = (**guard).clone();
    f(&mut next);
    *guard = Arc::new(next);
}

pub(super) fn pick_preferred_lsp(
    snap: &LspUiSnapshot,
    ws: &Path,
    file: &Path,
) -> Option<&'static ServerSpec> {
    servers_for_path(file)
        .into_iter()
        .filter(|s| matches!(s.kind, ToolKind::Lsp | ToolKind::Both))
        .min_by_key(|s| -> u8 {
            let en = snap.overrides.get(&s.id).is_none_or(|(_, e)| *e);
            let has_bin = snap.installed.get(&s.id).is_some_and(|(p, _)| p.is_some());
            if snap
                .live_servers
                .iter()
                .any(|i| i.key == ServerKey::new(ws, s.id))
            {
                0
            } else if en && has_bin {
                1
            } else {
                2 + u8::from(!en)
            }
        })
}

pub(super) fn build_catalog_entry(
    snap: &LspUiSnapshot,
    ws: Option<&Path>,
    id: ServerId,
) -> LspCatalogEntry {
    let key = ws.map(|r| ServerKey::new(r, id));
    let info = key
        .as_ref()
        .and_then(|k| snap.live_servers.iter().find(|e| e.key == *k));
    let (custom_path, enabled) = snap.overrides.get(&id).cloned().unwrap_or((None, true));
    let (installed_path, managed_installed) =
        snap.installed.get(&id).cloned().unwrap_or((None, false));
    let failed = key.as_ref().and_then(|k| snap.start_errors.get(k));
    let unusable = (id == ServerId::RustAnalyzer)
        .then(|| snap.rust_analyzer_errors.get(&rust_analyzer_key(ws)))
        .flatten();
    LspCatalogEntry {
        spec: spec_for(id),
        is_stand_in: unusable.is_some()
            && info.is_none()
            && !managed_installed
            && custom_path.is_none(),
        installed_path,
        managed_installed,
        custom_path,
        enabled,
        project_opted_in: key
            .as_ref()
            .is_some_and(|k| snap.project_opt_ins.contains(k)),
        running: info.is_some(),
        starting: key.as_ref().is_some_and(|k| snap.starting.contains(k)),
        start_error: failed
            .map(|failed| &failed.reason)
            .or(unusable)
            .filter(|_| info.is_none())
            .cloned(),
        is_program_unusable: unusable.is_some()
            || failed.is_some_and(|failed| failed.is_program_unusable),
        is_removing: snap.removing.contains(&id),
        rss_bytes: info.and_then(|i| i.rss_bytes),
        download: snap.downloads.get(&id).cloned(),
    }
}
