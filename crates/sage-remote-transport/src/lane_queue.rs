//! RAII byte-bounded outbound lane queues (`#1411`) and fair data-lane caps (`#1418`).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use sage_host_protocol::frame::WireFrame;
use sage_host_protocol::rpc::{
    ArtifactOpRequest, GitOpRequest, HostRequest, TerminalOpRequest, WorkspaceOpRequest,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::time::Instant;

pub const CONTROL_CHANNEL_CAP: usize = 64;
pub const REPLY_CHANNEL_CAP: usize = 64;
pub const DATA_CHANNEL_CAP: usize = 256;

pub const CONTROL_MAX_QUEUED_BYTES: usize = 2 * 1024 * 1024;
pub const REPLY_MAX_QUEUED_BYTES: usize = 8 * 1024 * 1024;
pub const DATA_MAX_QUEUED_BYTES: usize = 16 * 1024 * 1024;
pub const PERMIT_UNIT_BYTES: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaneQueueCaps {
    pub control_cap: usize,
    pub reply_cap: usize,
    pub data_cap: usize,
    pub control_max_bytes: usize,
    pub reply_max_bytes: usize,
    pub data_max_bytes: usize,
}

impl Default for LaneQueueCaps {
    fn default() -> Self {
        Self {
            control_cap: CONTROL_CHANNEL_CAP,
            reply_cap: REPLY_CHANNEL_CAP,
            data_cap: DATA_CHANNEL_CAP,
            control_max_bytes: CONTROL_MAX_QUEUED_BYTES,
            reply_max_bytes: REPLY_MAX_QUEUED_BYTES,
            data_max_bytes: DATA_MAX_QUEUED_BYTES,
        }
    }
}

impl LaneQueueCaps {
    pub fn split_data_caps(&self) -> (usize, usize, usize, usize) {
        let total_cap = self.data_cap.max(2);
        let tunnel_cap = (total_cap / 2).max(1);
        let rpc_cap = total_cap.saturating_sub(tunnel_cap).max(1);

        let total_bytes = self.data_max_bytes.max(PERMIT_UNIT_BYTES * 2);
        let tunnel_bytes = (total_bytes / 2).max(PERMIT_UNIT_BYTES);
        let rpc_bytes = total_bytes
            .saturating_sub(tunnel_bytes)
            .max(PERMIT_UNIT_BYTES);
        (rpc_cap, tunnel_cap, rpc_bytes, tunnel_bytes)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LaneQueueStats {
    pub control_queued_bytes: usize,
    pub reply_queued_bytes: usize,
    pub data_queued_bytes: usize,
    pub tunnel_queued_bytes: usize,
    pub outstanding_permits: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LaneSendError {
    #[error("outbound lane queue timed out before enqueue")]
    Timeout,
    #[error("outbound lane queue closed")]
    Closed,
}

#[derive(Debug)]
pub enum LaneTrySendError {
    Full(Box<WireFrame>),
    Closed(Box<WireFrame>),
}

impl LaneTrySendError {
    pub fn into_inner(self) -> WireFrame {
        match self {
            Self::Full(frame) | Self::Closed(frame) => *frame,
        }
    }
}

pub struct QueuedFrame {
    pub frame: WireFrame,
    pub estimated_bytes: usize,
    pub enqueued_at: Instant,
    queued_bytes: Arc<AtomicUsize>,
    _permit: OwnedSemaphorePermit,
}

impl Drop for QueuedFrame {
    fn drop(&mut self) {
        self.queued_bytes
            .fetch_sub(self.estimated_bytes, Ordering::AcqRel);
    }
}

#[derive(Clone)]
pub struct LaneSender {
    tx: mpsc::Sender<QueuedFrame>,
    budget: Arc<Semaphore>,
    max_permits: usize,
    max_bytes: usize,
    queued_bytes: Arc<AtomicUsize>,
}

pub struct LaneReceiver {
    rx: mpsc::Receiver<QueuedFrame>,
}

pub fn lane_channel(cap: usize, max_bytes: usize) -> (LaneSender, LaneReceiver) {
    let cap = cap.max(1);
    let max_bytes = max_bytes.max(PERMIT_UNIT_BYTES);
    let max_permits = bytes_to_permits(max_bytes);
    let (tx, rx) = mpsc::channel(cap);
    let sender = LaneSender {
        tx,
        budget: Arc::new(Semaphore::new(max_permits)),
        max_permits,
        max_bytes,
        queued_bytes: Arc::new(AtomicUsize::new(0)),
    };
    (sender, LaneReceiver { rx })
}

impl LaneSender {
    fn permit_count(&self, estimated_bytes: usize) -> u32 {
        let permits = bytes_to_permits(estimated_bytes).min(self.max_permits);
        u32::try_from(permits).unwrap_or(u32::MAX)
    }

    pub async fn send(&self, frame: WireFrame) -> Result<(), LaneSendError> {
        let estimated = estimate_frame_bytes(&frame);
        let permits = self.permit_count(estimated);
        let permit = Arc::clone(&self.budget)
            .acquire_many_owned(permits)
            .await
            .map_err(|_| LaneSendError::Closed)?;
        self.enqueue_with_permit(frame, estimated, permit).await
    }

    pub async fn send_with_deadline(
        &self,
        frame: WireFrame,
        deadline: Instant,
    ) -> Result<(), LaneSendError> {
        let estimated = estimate_frame_bytes(&frame);
        let permits = self.permit_count(estimated);
        let permit = tokio::time::timeout_at(
            deadline,
            Arc::clone(&self.budget).acquire_many_owned(permits),
        )
        .await
        .map_err(|_| LaneSendError::Timeout)?
        .map_err(|_| LaneSendError::Closed)?;

        let queued = self.wrap_queued(frame, estimated, permit);
        match tokio::time::timeout_at(deadline, self.tx.send(queued)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err(LaneSendError::Closed),
            Err(_) => Err(LaneSendError::Timeout),
        }
    }

    pub fn try_send(&self, frame: WireFrame) -> Result<(), LaneTrySendError> {
        if self.tx.is_closed() {
            return Err(LaneTrySendError::Closed(Box::new(frame)));
        }
        let estimated = estimate_frame_bytes(&frame);
        let permits = self.permit_count(estimated);
        let Ok(permit) = Arc::clone(&self.budget).try_acquire_many_owned(permits) else {
            return Err(LaneTrySendError::Full(Box::new(frame)));
        };
        let queued = self.wrap_queued(frame, estimated, permit);
        match self.tx.try_send(queued) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(mut q)) => {
                let placeholder = WireFrame::Ping { nonce: 0 };
                let returned = std::mem::replace(&mut q.frame, placeholder);
                Err(LaneTrySendError::Full(Box::new(returned)))
            }
            Err(mpsc::error::TrySendError::Closed(mut q)) => {
                let placeholder = WireFrame::Ping { nonce: 0 };
                let returned = std::mem::replace(&mut q.frame, placeholder);
                Err(LaneTrySendError::Closed(Box::new(returned)))
            }
        }
    }

    async fn enqueue_with_permit(
        &self,
        frame: WireFrame,
        estimated: usize,
        permit: OwnedSemaphorePermit,
    ) -> Result<(), LaneSendError> {
        let queued = self.wrap_queued(frame, estimated, permit);
        self.tx
            .send(queued)
            .await
            .map_err(|_| LaneSendError::Closed)
    }

    fn wrap_queued(
        &self,
        frame: WireFrame,
        estimated_bytes: usize,
        permit: OwnedSemaphorePermit,
    ) -> QueuedFrame {
        self.queued_bytes
            .fetch_add(estimated_bytes, Ordering::AcqRel);
        QueuedFrame {
            frame,
            estimated_bytes,
            enqueued_at: Instant::now(),
            queued_bytes: Arc::clone(&self.queued_bytes),
            _permit: permit,
        }
    }

    pub fn queued_bytes(&self) -> usize {
        self.queued_bytes.load(Ordering::Acquire)
    }

    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    pub fn outstanding_permits(&self) -> usize {
        self.max_permits
            .saturating_sub(self.budget.available_permits())
    }

    pub fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }
}

impl LaneReceiver {
    pub async fn recv(&mut self) -> Option<QueuedFrame> {
        self.rx.recv().await
    }

    pub fn try_recv(&mut self) -> Result<QueuedFrame, mpsc::error::TryRecvError> {
        self.rx.try_recv()
    }
}

fn bytes_to_permits(bytes: usize) -> usize {
    bytes.div_ceil(PERMIT_UNIT_BYTES).max(1)
}

fn base64_wire_len(raw_len: usize) -> usize {
    raw_len.div_ceil(3).saturating_mul(4)
}

/// Fast conservative wire-byte estimate used for outbound queue permit accounting (`#1411`).
pub fn estimate_frame_bytes(frame: &WireFrame) -> usize {
    const BASE_OVERHEAD: usize = 128;
    match frame {
        WireFrame::TunnelData { chunk, .. } | WireFrame::TerminalData { chunk, .. } => {
            BASE_OVERHEAD.saturating_add(base64_wire_len(chunk.len()))
        }
        WireFrame::RpcRequest { payload, .. } => {
            BASE_OVERHEAD.saturating_add(estimate_request_bytes(payload))
        }
        WireFrame::Ping { .. }
        | WireFrame::Pong { .. }
        | WireFrame::RpcCancel { .. }
        | WireFrame::TerminalCredit { .. }
        | WireFrame::TunnelCredit { .. } => 64,
        WireFrame::Hello {
            client_id,
            client_version,
            auth_proof,
            ..
        } => 256_usize
            .saturating_add(client_id.len())
            .saturating_add(client_version.len())
            .saturating_add(auth_proof.as_ref().map_or(0, String::len)),
        WireFrame::HelloAck { .. } | WireFrame::RpcResponse { .. } | WireFrame::Event { .. } => {
            1024
        }
    }
}

fn estimate_request_bytes(req: &HostRequest) -> usize {
    match req {
        HostRequest::ReadChanges { read, .. } => 64 + estimate_request_bytes(read),
        HostRequest::StagePromptAttachment { data, .. } => 256 + base64_wire_len(data.len()),
        HostRequest::SendPrompt {
            prompt_text,
            staged_attachment_ids,
            ..
        }
        | HostRequest::SteerTurn {
            prompt_text,
            staged_attachment_ids,
            ..
        } => 256 + prompt_text.len() + staged_attachment_ids.len() * 48,
        HostRequest::TerminalOp(op) => match op {
            TerminalOpRequest::Write { data, .. } => 128 + data.len().saturating_mul(4),
            TerminalOpRequest::WriteBatch { data, .. } => 128 + base64_wire_len(data.len()),
            TerminalOpRequest::Open {
                initial_command, ..
            } => 256 + initial_command.as_ref().map_or(0, String::len),
            TerminalOpRequest::Resize { .. }
            | TerminalOpRequest::Attach { .. }
            | TerminalOpRequest::Close { .. } => 128,
        },
        HostRequest::WorkspaceOp(op) => estimate_workspace_op_bytes(op),
        HostRequest::ArtifactOp(op) => estimate_artifact_op_bytes(op),
        HostRequest::GitOp(op) => match op {
            GitOpRequest::Commit { message, .. } => 256 + message.as_ref().map_or(0, String::len),
            GitOpRequest::Clone { url, .. } => 256 + url.len(),
            _ => 512,
        },
        HostRequest::SessionOp(_) => 512,
        HostRequest::BrowserMcpReply { .. } => 4096,
        HostRequest::LoadThreadMembersBatch { projects } => {
            256 + projects
                .iter()
                .map(|p| 64 + p.thread_ids.len() * 40)
                .sum::<usize>()
        }
        HostRequest::ListThreads { only, .. } => {
            256 + only.as_ref().map_or(0, |ids| ids.len() * 40)
        }
        _ => 256,
    }
}

fn estimate_workspace_op_bytes(op: &WorkspaceOpRequest) -> usize {
    match op {
        WorkspaceOpRequest::EditorSave { request, .. }
        | WorkspaceOpRequest::KeepUnsavedText { request, .. } => {
            512 + request
                .content
                .len()
                .saturating_add(request.content.len() / 8)
        }
        WorkspaceOpRequest::EditorSaveAs { request, .. }
        | WorkspaceOpRequest::EditorRebase { request, .. } => {
            512 + request
                .content
                .len()
                .saturating_add(request.content.len() / 8)
        }
        WorkspaceOpRequest::EditorSaveRanges { edits, .. } => {
            512 + edits.iter().map(|e| 32 + e.text.len()).sum::<usize>()
        }
        WorkspaceOpRequest::EditorSaveTransferChunk { bytes, .. } => {
            256 + base64_wire_len(bytes.len())
        }
        _ => 512,
    }
}

fn estimate_artifact_op_bytes(op: &ArtifactOpRequest) -> usize {
    match op {
        ArtifactOpRequest::Upsert {
            content, summary, ..
        } => 512 + content.len() + summary.len(),
        ArtifactOpRequest::AddAnnotation { comment, quote, .. } => {
            512 + comment.len() + quote.len()
        }
        ArtifactOpRequest::UpdateAnnotation { comment, .. } => 512 + comment.len(),
        _ => 512,
    }
}
