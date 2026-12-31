//! `HostId`-scoped turn dispatch, steering, cancel, and capability-negotiated 512 KiB pipelined
//! remote image staging (`#1416`).

use std::sync::{MutexGuard, PoisonError};

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::ClientIntentId;
use sage_acp_protocol::intent::ImageMediaType;
use sage_acp_service::access_rank;
use sage_core::error::{AppError, AppResult};
use sage_core::limits::{
    LEGACY_REMOTE_STAGE_CHUNK_BYTES, MAX_CONCURRENT_ATTACHMENT_CHUNKS,
    MAX_PENDING_ATTACHMENT_STAGE_BYTES, REMOTE_STAGE_CHUNK_BYTES,
};
use sage_host_protocol::event::{HostEvent, HostEventEnvelope};
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{HostRequest, HostResponse};
use tokio::task::JoinSet;

use super::remote_hosts::transport::lock;
use super::{BackendRuntime, SaveFirst, SendPromptRequest, SteerTurnRequest};

struct PlannedImageChunk {
    upload_id: String,
    media_type: String,
    chunk_index: u32,
    total_chunks: u32,
    data: Vec<u8>,
}

async fn stage_prompt_images(
    rt: &BackendRuntime,
    host_id: HostId,
    images: Vec<(ImageMediaType, Vec<u8>)>,
) -> AppResult<Vec<String>> {
    if images.is_empty() {
        return Ok(Vec::new());
    }
    let use_batch = match host_id {
        HostId::Remote(iid) => rt
            .remote_host_capabilities(iid)
            .is_some_and(|c| c.prompt_attachment_batch),
        HostId::Local => false,
    };

    if !use_batch {
        let mut staged_attachment_ids = Vec::with_capacity(images.len());
        for (idx, (media_type, bytes)) in images.into_iter().enumerate() {
            let upload_id = format!("up-{}-{idx}", uuid::Uuid::new_v4().simple());
            let total_chunks = bytes.len().div_ceil(LEGACY_REMOTE_STAGE_CHUNK_BYTES).max(1) as u32;
            let media_str = media_type.as_str().to_owned();
            if bytes.is_empty() {
                rt.call_host(
                    host_id,
                    HostRequest::StagePromptAttachment {
                        upload_id: upload_id.clone(),
                        chunk_index: 0,
                        total_chunks: 1,
                        media_type: media_str,
                        data: Vec::new(),
                    },
                )
                .await?;
            } else {
                for (ci, chunk) in bytes.chunks(LEGACY_REMOTE_STAGE_CHUNK_BYTES).enumerate() {
                    rt.call_host(
                        host_id,
                        HostRequest::StagePromptAttachment {
                            upload_id: upload_id.clone(),
                            chunk_index: ci as u32,
                            total_chunks,
                            media_type: media_str.clone(),
                            data: chunk.to_vec(),
                        },
                    )
                    .await?;
                }
            }
            staged_attachment_ids.push(upload_id);
        }
        return Ok(staged_attachment_ids);
    }

    // Negotiated bounded concurrent 512 KiB chunk pipelining (<= 4 concurrent, <= 2 MiB pending, #1416).
    let mut staged_attachment_ids = Vec::with_capacity(images.len());
    let mut planned = Vec::new();
    for (idx, (media_type, bytes)) in images.into_iter().enumerate() {
        let upload_id = format!("up-{}-{idx}", uuid::Uuid::new_v4().simple());
        let total_chunks = bytes.len().div_ceil(REMOTE_STAGE_CHUNK_BYTES).max(1) as u32;
        let media_str = media_type.as_str().to_owned();
        if bytes.is_empty() {
            planned.push(PlannedImageChunk {
                upload_id: upload_id.clone(),
                media_type: media_str,
                chunk_index: 0,
                total_chunks: 1,
                data: Vec::new(),
            });
        } else {
            for (ci, chunk) in bytes.chunks(REMOTE_STAGE_CHUNK_BYTES).enumerate() {
                planned.push(PlannedImageChunk {
                    upload_id: upload_id.clone(),
                    media_type: media_str.clone(),
                    chunk_index: ci as u32,
                    total_chunks,
                    data: chunk.to_vec(),
                });
            }
        }
        staged_attachment_ids.push(upload_id);
    }

    let mut in_flight: JoinSet<AppResult<usize>> = JoinSet::new();
    let mut pending_bytes = 0usize;
    for chunk in planned {
        let chunk_len = chunk.data.len();
        while in_flight.len() >= MAX_CONCURRENT_ATTACHMENT_CHUNKS
            || (!in_flight.is_empty()
                && pending_bytes.saturating_add(chunk_len) > MAX_PENDING_ATTACHMENT_STAGE_BYTES)
        {
            if let Some(done) = in_flight.join_next().await {
                let finished_len = done.map_err(|e| AppError::InvalidRequest(e.to_string()))??;
                pending_bytes = pending_bytes.saturating_sub(finished_len);
            }
        }
        pending_bytes = pending_bytes.saturating_add(chunk_len);
        let rt_c = rt.clone();
        in_flight.spawn(async move {
            rt_c.call_host(
                host_id,
                HostRequest::StagePromptAttachment {
                    upload_id: chunk.upload_id,
                    chunk_index: chunk.chunk_index,
                    total_chunks: chunk.total_chunks,
                    media_type: chunk.media_type,
                    data: chunk.data,
                },
            )
            .await?;
            Ok(chunk_len)
        });
    }
    while let Some(done) = in_flight.join_next().await {
        let finished_len = done.map_err(|e| AppError::InvalidRequest(e.to_string()))??;
        pending_bytes = pending_bytes.saturating_sub(finished_len);
    }
    Ok(staged_attachment_ids)
}

pub fn clamp_access_mode_to_host_max(
    requested: SessionAccessMode,
    max_access_mode: SessionAccessMode,
) -> SessionAccessMode {
    if access_rank(requested) <= access_rank(max_access_mode) {
        requested
    } else {
        max_access_mode
    }
}

impl BackendRuntime {
    pub fn remote_host_max_access_mode(&self, host_id: HostId) -> Option<SessionAccessMode> {
        let HostId::Remote(iid) = host_id else {
            return None;
        };
        self.settings()
            .get_remote_host(&iid.to_string())
            .ok()
            .flatten()
            .map(|r| r.max_access_mode)
    }

    pub fn clamp_access_mode_for_host(
        &self,
        host_id: HostId,
        requested: SessionAccessMode,
    ) -> SessionAccessMode {
        match self.remote_host_max_access_mode(host_id) {
            Some(max) => clamp_access_mode_to_host_max(requested, max),
            None => requested,
        }
    }

    pub fn send_prompt_for_host(
        &self,
        host_id: HostId,
        req: SendPromptRequest,
        save_first: SaveFirst,
    ) {
        self.send_prompt_for_host_with_intent(host_id, req, None, save_first);
    }

    pub fn send_prompt_for_host_with_intent(
        &self,
        host_id: HostId,
        req: SendPromptRequest,
        client_intent_id: Option<ClientIntentId>,
        save_first: SaveFirst,
    ) {
        if host_id.is_local() {
            self.inner.engine.send_prompt_async(req, save_first);
            return;
        }
        let rt = self.clone();
        let task_chat_id = req.chat_id.clone();
        self.remote_sends().push(task_chat_id.clone());
        let handle = self.tokio_handle().spawn(async move {
            save_first();
            let (project_id, chat_id) = (req.project_id.clone(), req.chat_id.clone());
            let prompt = req.prompt_text.clone();
            let sent = rt.send_remote_prompt(host_id, req, client_intent_id).await;
            {
                let mut sends = rt.remote_sends();
                if let Some(ended) = sends.iter().position(|chat| *chat == chat_id) {
                    sends.swap_remove(ended);
                }
            }
            lock(&rt.inner.remote_send_tasks).remove(&chat_id);
            let event = match sent {
                Ok(_) => HostEvent::ProjectionChanged {
                    project_id,
                    chat_id,
                },
                Err(err) => HostEvent::SendFailed {
                    chat_id,
                    prompt,
                    error: err.to_string(),
                },
            };
            rt.emit_host_event(HostEventEnvelope { host_id, event });
        });
        if let Some(prev) =
            lock(&self.inner.remote_send_tasks).insert(task_chat_id, handle.abort_handle())
        {
            prev.abort();
        }
    }

    pub(super) fn remote_sends(&self) -> MutexGuard<'_, Vec<String>> {
        let sends = self.inner.remote_sends.lock();
        sends.unwrap_or_else(PoisonError::into_inner)
    }

    async fn send_remote_prompt(
        &self,
        host_id: HostId,
        req: SendPromptRequest,
        client_intent_id: Option<ClientIntentId>,
    ) -> AppResult<HostResponse> {
        let staged_attachment_ids = stage_prompt_images(self, host_id, req.images).await?;
        let wire = HostRequest::SendPrompt {
            client_intent_id: client_intent_id.unwrap_or_default(),
            project_id: req.project_id,
            chat_id: req.chat_id,
            binding_id: req.binding_id,
            model_id: req.model_id,
            effort: req.effort,
            access_mode: self.clamp_access_mode_for_host(host_id, req.access_mode),
            prompt_text: req.prompt_text,
            staged_attachment_ids,
        };
        self.call_host(host_id, wire).await
    }

    pub fn steer_turn_for_host(
        &self,
        host_id: HostId,
        req: SteerTurnRequest,
        save_first: SaveFirst,
    ) {
        if host_id.is_local() {
            self.inner.engine.steer_turn_async(req, save_first);
            return;
        }
        let rt = self.clone();
        self.tokio_handle().spawn(async move {
            save_first();
            let Ok(staged_attachment_ids) = stage_prompt_images(&rt, host_id, req.images).await
            else {
                rt.emit_host_event(HostEventEnvelope {
                    host_id,
                    event: HostEvent::SteerFallback {
                        chat_id: req.chat_id,
                        queue_id: req.queue_id,
                    },
                });
                return;
            };
            let plans_under = req
                .plans_under
                .map(|m| rt.clamp_access_mode_for_host(host_id, m));
            let wire = HostRequest::SteerTurn {
                project_id: req.project_id,
                chat_id: req.chat_id.clone(),
                session_id: req.session_id,
                turn_id: req.turn_id,
                binding_id: req.binding_id,
                queue_id: req.queue_id,
                prompt_text: req.prompt_text,
                staged_attachment_ids,
                plans_under,
            };
            match rt.call_host(host_id, wire).await {
                Ok(_) => rt.emit_host_event(HostEventEnvelope {
                    host_id,
                    event: HostEvent::SteerAccepted {
                        chat_id: req.chat_id,
                        queue_id: req.queue_id,
                    },
                }),
                Err(_) => rt.emit_host_event(HostEventEnvelope {
                    host_id,
                    event: HostEvent::SteerFallback {
                        chat_id: req.chat_id,
                        queue_id: req.queue_id,
                    },
                }),
            }
        });
    }

    pub fn cancel_pending_send_for_host(
        &self,
        host_id: HostId,
        project_id: Option<String>,
        chat_id: &str,
    ) -> bool {
        if host_id.is_local() {
            return self.inner.engine.cancel_pending_send(chat_id);
        }
        if let Some(handle) = lock(&self.inner.remote_send_tasks).remove(chat_id) {
            handle.abort();
            let mut sends = self.remote_sends();
            if let Some(ended) = sends.iter().position(|chat| chat == chat_id) {
                sends.swap_remove(ended);
            }
        }
        let rt = self.clone();
        let pid = project_id.unwrap_or_default();
        let cid = chat_id.to_owned();
        self.tokio_handle().spawn(async move {
            if let Err(err) = rt
                .call_host(
                    host_id,
                    HostRequest::CancelTurn {
                        project_id: pid,
                        chat_id: cid,
                        session_id: None,
                        turn_id: None,
                        binding_id: None,
                    },
                )
                .await
            {
                rt.emit_host_event(HostEventEnvelope {
                    host_id,
                    event: HostEvent::Toast {
                        message: format!("Could not stop the agent: {err}"),
                        is_error: true,
                    },
                });
            }
        });
        true
    }

    pub fn cancel_turn_for_host(
        &self,
        host_id: HostId,
        project_id: String,
        chat_id: String,
        session_id: String,
        turn_id: String,
        binding_id: String,
    ) {
        if host_id.is_local() {
            self.inner
                .engine
                .cancel_turn_async(project_id, chat_id, session_id, turn_id, binding_id);
            return;
        }
        let rt = self.clone();
        self.tokio_handle().spawn(async move {
            if let Err(err) = rt
                .call_host(
                    host_id,
                    HostRequest::CancelTurn {
                        project_id,
                        chat_id,
                        session_id: Some(session_id),
                        turn_id: Some(turn_id),
                        binding_id: Some(binding_id),
                    },
                )
                .await
            {
                rt.emit_host_event(HostEventEnvelope {
                    host_id,
                    event: HostEvent::Toast {
                        message: format!("Could not stop the agent: {err}"),
                        is_error: true,
                    },
                });
            }
        });
    }
}
