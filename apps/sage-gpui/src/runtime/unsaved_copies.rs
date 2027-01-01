//! Copies of unsaved text, and what must still reach other computers before Sage closes.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use sage_core::error::{AppError, AppResult};
use sage_domain::editor::BufferSnapshotRequest;
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{HostRequest, WorkspaceOpRequest};
use tokio::task::{JoinHandle, JoinSet};

use super::BackendRuntime;

const LONGEST_QUIT_WAIT: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(crate) struct RemoteCopies {
    turns: Mutex<HashMap<HostId, Arc<tokio::sync::Mutex<()>>>>,
    is_quitting: AtomicBool,
}

impl RemoteCopies {
    fn turn_on(&self, host: HostId) -> Arc<tokio::sync::Mutex<()>> {
        let mut turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(turns.entry(host).or_default())
    }
}

impl BackendRuntime {
    pub fn keep_unsaved_text(
        &self,
        project_id: &str,
        request: BufferSnapshotRequest,
        latest_revision: &AtomicU64,
    ) -> AppResult<()> {
        let host = self.host_for_project(project_id);
        if host.is_local() {
            let engine = &self.inner.engine;
            return engine.keep_unsaved_text(project_id, request, latest_revision);
        }
        let copies = &self.inner.remote_hosts.unsaved_copies;
        let turn = copies.turn_on(host);
        let _one_at_a_time = turn.blocking_lock();
        let is_dropped =
            copies.is_quitting.load(Ordering::Acquire) && !request.resource.is_untitled();
        if is_dropped || latest_revision.load(Ordering::Acquire) != request.revision {
            return Ok(());
        }
        let op = WorkspaceOpRequest::KeepUnsavedText {
            project_id: project_id.to_owned(),
            request,
        };
        self.remote_workspace_value(host, op)
    }

    pub fn forget_unsaved_text(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        revision: u64,
        latest_revision: &AtomicU64,
    ) -> AppResult<()> {
        let host = self.host_for_project(project_id);
        if host.is_local() {
            let engine = &self.inner.engine;
            return engine.forget_unsaved_text(project_id, resource, revision, latest_revision);
        }
        let turn = self.inner.remote_hosts.unsaved_copies.turn_on(host);
        let _one_at_a_time = turn.blocking_lock();
        if latest_revision.load(Ordering::Acquire) != revision {
            return Ok(());
        }
        self.discard_unsaved_text(project_id, resource)
    }

    pub(crate) fn quit_without_saving(
        &self,
        files: Vec<(String, ResourceRef)>,
    ) -> Vec<JoinHandle<bool>> {
        let copies = &self.inner.remote_hosts.unsaved_copies;
        copies.is_quitting.store(true, Ordering::Release);
        let mut by_host: HashMap<HostId, Vec<(String, ResourceRef)>> = HashMap::new();
        for file in files {
            let host = self.host_for_project(&file.0);
            by_host.entry(host).or_default().push(file);
        }
        if let Some(local) = by_host.remove(&HostId::Local) {
            self.inner.engine.quit_without_saving(&local);
        }
        let discard = |(host, files)| {
            let (runtime, turn) = (self.clone(), copies.turn_on(host));
            self.finish_before_quit(async move {
                let _one_at_a_time = turn.lock().await;
                runtime.discard_remote_copies(host, files).await
            })
        };
        by_host.into_iter().map(discard).collect()
    }

    async fn discard_remote_copies(
        &self,
        host: HostId,
        files: Vec<(String, ResourceRef)>,
    ) -> AppResult<()> {
        let mut discards = JoinSet::new();
        for (project_id, resource) in files {
            let runtime = self.clone();
            let op = WorkspaceOpRequest::EditorDiscard {
                project_id,
                resource,
            };
            discards
                .spawn(async move { runtime.call_host(host, HostRequest::WorkspaceOp(op)).await });
        }
        let answers = discards.join_all().await;
        answers.into_iter().try_for_each(|answer| answer.map(drop))
    }

    pub(crate) fn finish_before_quit(
        &self,
        work: impl Future<Output = AppResult<()>> + Send + 'static,
    ) -> JoinHandle<bool> {
        let flush_guard = self.begin_quit_flush();
        self.tokio_handle().spawn(async move {
            let _flush_guard = flush_guard;
            let done = tokio::time::timeout(LONGEST_QUIT_WAIT, work).await;
            let done = done.unwrap_or_else(|_| {
                Err(AppError::InvalidRequest(
                    "the other host did not answer in time".into(),
                ))
            });
            if let Err(error) = &done {
                tracing::warn!(%error, "the last work for another computer was not finished");
            }
            done.is_ok()
        })
    }
}
