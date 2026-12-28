//! Helper types and initialization functions for `LocalHostEngine`.

use std::collections::VecDeque;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::Path;
use std::sync::{Arc, Mutex};

use sage_core::error::{AppError, AppResult};
use sage_db::database::Database;
use sage_host_protocol::event::HostEvent;
use sage_host_protocol::id::HostInstanceId;
use sage_host_protocol::rpc::HostRpcError;
use sage_repo_state::{RepoStateConfig, RepoStateEvent, RepoStateService, RootSpec};
use sage_workbench_store::{ProjectRegistryStore as _, SettingsStore};

pub(crate) const DATABASE_CLOSE_LIMIT: std::time::Duration = std::time::Duration::from_secs(1);
const KEPT_ORIGINALS: usize = 8;

pub type Picture = (sage_acp_protocol::intent::ImageMediaType, Vec<u8>);

#[derive(Default)]
pub(crate) struct SentOriginals(Mutex<VecDeque<(String, Picture)>>);

impl SentOriginals {
    pub(crate) fn keep(&self, images: &sage_acp_core::PromptImages) {
        let Ok(mut kept) = self.0.lock() else {
            return;
        };
        for image in images.0.iter() {
            let Some((_, copy)) = image.preview() else {
                continue;
            };
            let key = content_hash_hex(copy);
            kept.retain(|(known, _)| *known != key);
            if kept.len() >= KEPT_ORIGINALS {
                kept.pop_front();
            }
            kept.push_back((key, (image.media_type, image.bytes.clone())));
        }
    }

    pub(crate) fn of(&self, copy: &[u8]) -> Option<Picture> {
        let key = content_hash_hex(copy);
        let kept = self.0.lock().ok()?;
        kept.iter()
            .find(|(known, _)| *known == key)
            .map(|(_, original)| original.clone())
    }
}

fn content_hash_hex(bytes: &[u8]) -> String {
    let mut hash: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    for &b in bytes {
        hash ^= u128::from(b);
        hash = hash.wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b);
    }
    format!("{hash:032x}")
}

#[derive(Debug, thiserror::Error)]
pub enum HostEngineError {
    #[error("application error: {0}")]
    App(#[from] AppError),
    #[error("tokio runtime initialization failed: {0}")]
    TokioInit(std::io::Error),
    #[error("host-id file error: {0}")]
    HostId(std::io::Error),
}

pub(crate) struct BackgroundTokioRuntime(pub(crate) Option<tokio::runtime::Runtime>);

impl Drop for BackgroundTokioRuntime {
    fn drop(&mut self) {
        if let Some(rt) = self.0.take() {
            rt.shutdown_background();
        }
    }
}

pub(crate) fn build_repo_state(
    database: &Database,
    settings: &SettingsStore,
    tokio: &tokio::runtime::Handle,
    is_headless: bool,
    emit: Arc<dyn Fn(HostEvent) + Send + Sync>,
) -> RepoStateService {
    let database = database.clone();
    RepoStateService::new(RepoStateConfig {
        runtime: tokio.clone(),
        roots: Arc::new(move |project_id: &str| {
            Ok(database
                .root_records(project_id)?
                .into_iter()
                .map(|root| RootSpec {
                    root_id: root.id,
                    path: root.absolute_path,
                })
                .collect())
        }),
        settings: Some(settings.clone()),
        gh: Default::default(),
        events: Arc::new(move |event| {
            let project_id = match event {
                RepoStateEvent::GitUnavailable { .. } if is_headless => return,
                RepoStateEvent::GitChanged { project_id, .. }
                | RepoStateEvent::GitUnavailable { project_id }
                | RepoStateEvent::FilesChanged { project_id } => Some(project_id),
                RepoStateEvent::PullRequestsChanged => None,
            };
            emit(HostEvent::RepoStateChanged { project_id });
        }),
    })
}

pub(crate) fn read_or_create_host_id(profile_dir: &Path) -> AppResult<HostInstanceId> {
    let path = profile_dir.join("host-id");
    if let Ok(meta) = std::fs::symlink_metadata(&path)
        && meta.file_type().is_symlink()
    {
        return Err(AppError::InvalidRequest(
            "refusing symlinked host-id file".into(),
        ));
    }
    if let Ok(raw) = std::fs::read_to_string(&path)
        && let Ok(id) = HostInstanceId::parse(&raw)
    {
        return Ok(id);
    }
    let id = HostInstanceId::new();
    let tmp = profile_dir.join(".host-id.tmp");
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp)?;
    file.write_all(id.to_string().as_bytes())?;
    file.flush()?;
    drop(file);
    std::fs::rename(&tmp, &path)?;
    Ok(id)
}

pub fn map_app_error(err: AppError) -> HostRpcError {
    match err {
        AppError::InvalidRequest(message) => HostRpcError::InvalidRequest { message },
        AppError::Unsupported(message) => HostRpcError::Unsupported { message },
        AppError::ResourceLimit(message) => HostRpcError::CapacityExceeded { message },
        AppError::GitTimedOut { .. } => HostRpcError::Timeout {
            message: err.public_message(),
        },
        other => HostRpcError::InvalidRequest {
            message: other.public_message(),
        },
    }
}
