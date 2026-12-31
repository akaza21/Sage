//! Auxiliary dispatch helpers: traced RPC entry (`#1383`), cached host status (`#1415`),
//! delegated subthread helpers, and prompt attachment staging (`#1416`).

use std::sync::{Arc, PoisonError};

use sage_core::perf_trace::WireTraceSpan;
use sage_host_protocol::rpc::{HostRequest, HostResponse, HostRpcError, HostStatusResponse};

use crate::dispatch_trace::{current_arch, current_os_kind, scope_rpc_trace};
use crate::git_wire_repository::invalid;
use crate::local_engine::{LocalHostEngine, map_app_error};

impl LocalHostEngine {
    /// Dispatches `req` while optionally recording `#1383` host `WireTraceSpan`s when
    /// `action_id` is present. Zero allocation and zero timer overhead when `action_id` is `None`.
    pub async fn dispatch_traced(
        self: &Arc<Self>,
        client_id: &str,
        req: HostRequest,
        action_id: Option<u64>,
    ) -> (
        Result<HostResponse, HostRpcError>,
        Option<Vec<WireTraceSpan>>,
    ) {
        let Some(id) = action_id else {
            return (self.dispatch(client_id, req).await, None);
        };
        let (result, spans) = scope_rpc_trace(
            id,
            self.dispatch(client_id, req),
            |res: &Result<HostResponse, HostRpcError>| match res {
                Ok(resp) => sage_core::encoded_len::encoded_len(resp).unwrap_or(0) as u64,
                Err(_) => 0,
            },
        )
        .await;
        (result, Some(spans))
    }

    pub fn status_snapshot(&self, connected_clients: u32) -> HostStatusResponse {
        let mem = self
            .inner
            .self_memory_sampler
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .sample();
        HostStatusResponse {
            host_id: self.host_instance_id(),
            host_name: self.host_name(),
            os: current_os_kind(),
            arch: current_arch(),
            host_version: env!("CARGO_PKG_VERSION").to_owned(),
            daemon_pid: std::process::id(),
            server_kind: self.server_kind(),
            connected_clients,
            active_turns: self.active_turn_count(),
            active_ptys: self.active_pty_count(),
            uptime_secs: self.uptime_secs(),
            idle_exit_secs: self.idle_exit_secs(),
            memory_bytes: mem.bytes,
            memory_sample_age_ms: mem.available.then_some(mem.age_ms),
        }
    }

    pub(crate) fn parent_of_subthread(
        &self,
        project_id: &str,
        subthread_id: &str,
    ) -> Result<String, HostRpcError> {
        sage_workbench_store::get_delegated_subthread(self.database(), project_id, subthread_id)
            .map_err(invalid)?
            .map(|subthread| subthread.parent_chat_id)
            .ok_or_else(|| HostRpcError::NotFound {
                message: "delegated subthread not found".into(),
            })
    }

    pub(crate) fn verify_staged_attachment_owner(
        &self,
        client_id: &str,
        staged_attachment_ids: &[String],
    ) -> Result<(), HostRpcError> {
        if staged_attachment_ids.is_empty() {
            return Ok(());
        }
        self.inner
            .staged_uploads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .verify_owner(client_id, staged_attachment_ids)
    }

    pub(crate) fn handle_stage_prompt_attachment(
        &self,
        client_id: &str,
        upload_id: String,
        chunk_index: u32,
        total_chunks: u32,
        media_type: String,
        data: Vec<u8>,
    ) -> Result<HostResponse, HostRpcError> {
        let root = self
            .database()
            .image_artifact_root()
            .map_err(map_app_error)?;
        let complete = self
            .inner
            .staged_uploads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .stage_chunk(
                root,
                client_id,
                upload_id.clone(),
                chunk_index,
                total_chunks,
                &media_type,
                data,
            )?;
        Ok(HostResponse::AttachmentStaged {
            upload_id,
            complete,
        })
    }
}
