//! Repository clone RPC handler and drop-cancellation guard.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sage_host_protocol::event::HostEvent;
use sage_host_protocol::id::RemotePath;
use sage_host_protocol::rpc::{GitOpRequest, GitOpResponse, HostRpcError};

use crate::list_dir::expand_remote_path;
use crate::local_engine::{LocalHostEngine, map_app_error};

pub(crate) struct CloneAbortGuard {
    engine: Arc<LocalHostEngine>,
    clone_id: Option<String>,
}

impl CloneAbortGuard {
    pub(crate) fn for_request(engine: Arc<LocalHostEngine>, req: &GitOpRequest) -> Self {
        let clone_id = match req {
            GitOpRequest::Clone { clone_id, .. } => clone_id.clone(),
            _ => None,
        };
        Self { engine, clone_id }
    }

    pub(crate) fn disarm(&mut self) {
        self.clone_id = None;
    }
}

impl Drop for CloneAbortGuard {
    fn drop(&mut self) {
        if let Some(id) = self.clone_id.take() {
            self.engine.cancel_clone_by_id(&id);
        }
    }
}

pub(super) fn handle_clone_op(
    engine: &LocalHostEngine,
    url: String,
    parent_dir: RemotePath,
    clone_id: Option<String>,
) -> Result<GitOpResponse, HostRpcError> {
    let parent_path = expand_remote_path(parent_dir.as_str())?;
    let progress_engine = engine.clone();
    let progress_id = clone_id.clone();
    let last_sent = Arc::new(Mutex::new(Option::<Instant>::None));
    let path = engine
        .clone_repository_named(
            clone_id,
            &url,
            &parent_path,
            Arc::new(AtomicBool::new(false)),
            move |line| {
                let Some(id) = progress_id.as_ref() else {
                    return;
                };
                let now = Instant::now();
                let should_emit = {
                    let mut guard = last_sent
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if guard.is_none_or(|t| now.duration_since(t) >= Duration::from_millis(120)) {
                        *guard = Some(now);
                        true
                    } else {
                        false
                    }
                };
                if should_emit {
                    progress_engine.emit(HostEvent::CloneProgress {
                        clone_id: id.clone(),
                        line: line.trim_start_matches("remote: ").to_owned(),
                    });
                }
            },
        )
        .map_err(map_app_error)?;
    let clean = sage_core::win32_path::simplified(&path);
    let cloned_path = RemotePath::new(clean.to_string_lossy().into_owned()).map_err(|err| {
        HostRpcError::InvalidRequest {
            message: err.to_string(),
        }
    })?;
    Ok(GitOpResponse::Clone { cloned_path })
}
