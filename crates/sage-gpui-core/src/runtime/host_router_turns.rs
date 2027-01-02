//! `HostId`-scoped turn dispatch, steering, cancel, and capability-negotiated 512 KiB pipelined
//! remote image staging (`#1416`).

use std::collections::HashSet;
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

fn steer_task_key(chat_id: &str) -> String {
    format!("steer:{chat_id}")
}

fn plan_image_chunks(
    images: Vec<(ImageMediaType, Vec<u8>)>,
    chunk_bytes: usize,
) -> (Vec<String>, Vec<PlannedImageChunk>) {
    let mut ids = Vec::with_capacity(images.len());
    let mut planned = Vec::new();
    for (idx, (media_type, bytes)) in images.into_iter().enumerate() {
        let upload_id = format!("up-{}-{idx}", uuid::Uuid::new_v4().simple());
        let media_str = media_type.as_str().to_owned();
        let total_chunks = bytes.len().div_ceil(chunk_bytes).max(1) as u32;
        let slices: Vec<&[u8]> = if bytes.is_empty() {
            vec![&[][..]]
        } else {
            bytes.chunks(chunk_bytes).collect()
        };
        for (ci, slice) in slices.into_iter().enumerate() {
            planned.push(PlannedImageChunk {
                upload_id: upload_id.clone(),
                media_type: media_str.clone(),
                chunk_index: ci as u32,
                total_chunks,
                data: slice.to_vec(),
            });
        }
        ids.push(upload_id);
    }
    (ids, planned)
}

async fn send_stage_chunk(
    rt: &BackendRuntime,
    host_id: HostId,
    chunk: PlannedImageChunk,
) -> AppResult<(String, usize, bool)> {
    let expected = chunk.upload_id.clone();
    let chunk_len = chunk.data.len();
    let req = HostRequest::StagePromptAttachment {
        upload_id: chunk.upload_id,
        chunk_index: chunk.chunk_index,
        total_chunks: chunk.total_chunks,
        media_type: chunk.media_type,
        data: chunk.data,
    };
    match rt.call_host(host_id, req).await? {
        HostResponse::AttachmentStaged {
            upload_id,
            complete,
        } if upload_id == expected => Ok((expected, chunk_len, complete)),
        HostResponse::AttachmentStaged { upload_id, .. } => Err(AppError::InvalidRequest(format!(
            "mismatched staged attachment id '{upload_id}' (expected '{expected}')"
        ))),
        _ => Err(AppError::InvalidRequest(
            "unexpected StagePromptAttachment response".into(),
        )),
    }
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
    let chunk_bytes = if use_batch {
        REMOTE_STAGE_CHUNK_BYTES
    } else {
        LEGACY_REMOTE_STAGE_CHUNK_BYTES
    };
    let (staged_ids, planned) = plan_image_chunks(images, chunk_bytes);
    let mut completed: HashSet<String> = HashSet::with_capacity(staged_ids.len());

    if !use_batch {
        for chunk in planned {
            let (uid, _, done) = send_stage_chunk(rt, host_id, chunk).await?;
            if done {
                completed.insert(uid);
            }
        }
    } else {
        // Negotiated bounded concurrent 512 KiB chunk pipelining (<= 4 concurrent, <= 2 MiB pending, #1416).
        let mut in_flight: JoinSet<AppResult<(String, usize, bool)>> = JoinSet::new();
        let mut pending_bytes = 0usize;
        for chunk in planned {
            let chunk_len = chunk.data.len();
            while in_flight.len() >= MAX_CONCURRENT_ATTACHMENT_CHUNKS
                || (!in_flight.is_empty()
                    && pending_bytes.saturating_add(chunk_len) > MAX_PENDING_ATTACHMENT_STAGE_BYTES)
            {
                if let Some(res) = in_flight.join_next().await {
                    let (uid, len, done) =
                        res.map_err(|e| AppError::InvalidRequest(e.to_string()))??;
                    pending_bytes = pending_bytes.saturating_sub(len);
                    if done {
                        completed.insert(uid);
                    }
                }
            }
            pending_bytes = pending_bytes.saturating_add(chunk_len);
            let rt_c = rt.clone();
            in_flight.spawn(async move { send_stage_chunk(&rt_c, host_id, chunk).await });
        }
        while let Some(res) = in_flight.join_next().await {
            let (uid, len, done) = res.map_err(|e| AppError::InvalidRequest(e.to_string()))??;
            pending_bytes = pending_bytes.saturating_sub(len);
            if done {
                completed.insert(uid);
            }
        }
    }

    if let Some(missing) = staged_ids.iter().find(|id| !completed.contains(*id)) {
        return Err(AppError::InvalidRequest(format!(
            "prompt attachment '{missing}' did not complete staging"
        )));
    }
    Ok(staged_ids)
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
        self.register_remote_task(task_chat_id, handle.abort_handle());
    }

    fn register_remote_task(&self, key: String, abort: tokio::task::AbortHandle) {
        if abort.is_finished() {
            return;
        }
        if let Some(prev) = lock(&self.inner.remote_send_tasks).insert(key, abort) {
            prev.abort();
        }
    }

    fn abort_remote_tasks_for_chat(&self, chat_id: &str) {
        let mut tasks = lock(&self.inner.remote_send_tasks);
        let removed_send = tasks.remove(chat_id);
        let removed_steer = tasks.remove(&steer_task_key(chat_id));
        drop(tasks);
        if let Some(handle) = removed_send {
            handle.abort();
            let mut sends = self.remote_sends();
            if let Some(ended) = sends.iter().position(|chat| chat == chat_id) {
                sends.swap_remove(ended);
            }
        }
        if let Some(handle) = removed_steer {
            handle.abort();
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
        let steer_key = steer_task_key(&req.chat_id);
        let steer_key_done = steer_key.clone();
        let handle = self.tokio_handle().spawn(async move {
            save_first();
            let event = match stage_prompt_images(&rt, host_id, req.images).await {
                Ok(staged_attachment_ids) => {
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
                        Ok(_) => HostEvent::SteerAccepted {
                            chat_id: req.chat_id,
                            queue_id: req.queue_id,
                        },
                        Err(_) => HostEvent::SteerFallback {
                            chat_id: req.chat_id,
                            queue_id: req.queue_id,
                        },
                    }
                }
                Err(_) => HostEvent::SteerFallback {
                    chat_id: req.chat_id,
                    queue_id: req.queue_id,
                },
            };
            lock(&rt.inner.remote_send_tasks).remove(&steer_key_done);
            rt.emit_host_event(HostEventEnvelope { host_id, event });
        });
        self.register_remote_task(steer_key, handle.abort_handle());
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
        self.abort_remote_tasks_for_chat(chat_id);
        self.spawn_remote_cancel_turn(
            host_id,
            HostRequest::CancelTurn {
                project_id: project_id.unwrap_or_default(),
                chat_id: chat_id.to_owned(),
                session_id: None,
                turn_id: None,
                binding_id: None,
            },
        );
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
        self.abort_remote_tasks_for_chat(&chat_id);
        self.spawn_remote_cancel_turn(
            host_id,
            HostRequest::CancelTurn {
                project_id,
                chat_id,
                session_id: Some(session_id),
                turn_id: Some(turn_id),
                binding_id: Some(binding_id),
            },
        );
    }

    fn spawn_remote_cancel_turn(&self, host_id: HostId, req: HostRequest) {
        let rt = self.clone();
        self.tokio_handle().spawn(async move {
            if let Err(err) = rt.call_host(host_id, req).await {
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
