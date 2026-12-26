use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sage_core::sync::lock;
use sage_lsp::catalog::archive_format_for_url;
use sage_lsp::download::resolve_latest_github_release;
use sage_lsp::{
    ArchiveFormat, LspDownloadProgress, LspDownloadSpec, LspManager, LspPaths, ServerId,
    download_and_install, spec_for,
};
use tokio::sync::broadcast;

use super::LspRuntime;
use super::helpers::LspRuntimeEvent;
use super::snapshot::{LspDownloadState, LspUiSnapshot, resolve_installed_pair, update_snapshot};

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

impl LspRuntime {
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

#[expect(
    clippy::too_many_arguments,
    reason = "install helper coordinates snapshot, cancellation, paths, and event channels"
)]
fn run_install_blocking(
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
    let installed = resolve_installed_pair(id, paths, custom_path);
    update_snapshot(snapshot, |s| {
        s.installed.insert(id, installed);
        if let Some(st) = s.downloads.get_mut(&id) {
            (st.downloading, st.error) = (false, res.as_ref().err().cloned());
        }
    });
    lock(downloads).remove(&id);
    let _ = events_tx.send(LspRuntimeEvent::DownloadFinished(id, res));
}

async fn stop_all_for_server(mgr: &LspManager, id: ServerId) {
    let live = mgr.live_servers().await;
    for info in live {
        if info.key.server_id == id {
            let _ = mgr.stop_server(&info.key.workspace_root, id).await;
        }
    }
}

fn stop_server_id_blocking(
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

fn detect_archive_format(url: &str, fallback: ArchiveFormat) -> ArchiveFormat {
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
