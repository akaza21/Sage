//! `HostId`-scoped turn dispatch, steering, cancel, and chat lifecycle routing on `BackendRuntime`.

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::ClientIntentId;
use sage_acp_service::access_rank;
use sage_core::error::{AppError, AppResult};
use sage_host_protocol::event::{HostEvent, HostEventEnvelope};
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{HostRequest, HostResponse};

use super::{BackendRuntime, SaveFirst, SendPromptRequest, SteerTurnRequest};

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

fn decode_chat_id(resp: HostResponse) -> AppResult<String> {
    match resp {
        HostResponse::ChatId { chat_id } => Ok(chat_id),
        _ => Err(AppError::InvalidRequest("unexpected CreateChat".into())),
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
        if host_id.is_local() {
            self.inner.engine.send_prompt_async(req, save_first);
            return;
        }
        let rt = self.clone();
        self.tokio_handle().spawn(async move {
            save_first();
            let mut staged_attachment_ids = Vec::with_capacity(req.images.len());
            for (idx, (media_type, bytes)) in req.images.into_iter().enumerate() {
                let upload_id = format!("up-{}-{idx}", uuid::Uuid::new_v4().simple());
                let chunks: Vec<_> = bytes.chunks(48 * 1024).collect();
                let total_chunks = chunks.len().max(1) as u32;
                let media_str = media_type.as_str().to_owned();
                for (ci, chunk) in chunks.into_iter().enumerate() {
                    if let Err(err) = rt
                        .call_host(
                            host_id,
                            HostRequest::StagePromptAttachment {
                                upload_id: upload_id.clone(),
                                chunk_index: ci as u32,
                                total_chunks,
                                media_type: media_str.clone(),
                                data: chunk.to_vec(),
                            },
                        )
                        .await
                    {
                        rt.emit_host_event(HostEventEnvelope {
                            host_id,
                            event: HostEvent::SendFailed {
                                chat_id: req.chat_id,
                                prompt: req.prompt_text,
                                error: err.to_string(),
                            },
                        });
                        return;
                    }
                }
                staged_attachment_ids.push(upload_id);
            }
            let access_mode = rt.clamp_access_mode_for_host(host_id, req.access_mode);
            let wire = HostRequest::SendPrompt {
                client_intent_id: ClientIntentId::new(),
                project_id: req.project_id,
                chat_id: req.chat_id.clone(),
                binding_id: req.binding_id,
                model_id: req.model_id,
                effort: req.effort,
                access_mode,
                prompt_text: req.prompt_text.clone(),
                staged_attachment_ids,
            };
            if let Err(err) = rt.call_host(host_id, wire).await {
                rt.emit_host_event(HostEventEnvelope {
                    host_id,
                    event: HostEvent::SendFailed {
                        chat_id: req.chat_id,
                        prompt: req.prompt_text,
                        error: err.to_string(),
                    },
                });
            }
        });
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
                staged_attachment_ids: Vec::new(),
                plans_under,
            };
            if rt.call_host(host_id, wire).await.is_err() {
                rt.emit_host_event(HostEventEnvelope {
                    host_id,
                    event: HostEvent::SteerFallback {
                        chat_id: req.chat_id,
                        queue_id: req.queue_id,
                    },
                });
            }
        });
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
            let _ = rt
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
                .await;
        });
    }

    pub fn create_chat_for_host(
        &self,
        host_id: HostId,
        project_id: Option<&str>,
        main_chat_id: Option<&str>,
    ) -> AppResult<String> {
        match host_id {
            HostId::Local => match (project_id, main_chat_id) {
                (Some(pid), Some(main)) => self.inner.engine.create_side_thread(pid, main),
                (Some(pid), None) => self.inner.engine.create_chat(pid),
                (None, _) => self.inner.engine.create_private_chat(),
            },
            HostId::Remote(_) => decode_chat_id(self.call_host_blocking(
                host_id,
                HostRequest::CreateChat {
                    project_id: project_id.map(str::to_owned),
                    main_chat_id: main_chat_id.map(str::to_owned),
                },
            )?),
        }
    }

    pub async fn create_chat_on_host(
        &self,
        host_id: HostId,
        project_id: Option<&str>,
        main_chat_id: Option<&str>,
    ) -> AppResult<String> {
        match host_id {
            HostId::Local => self.create_chat_for_host(host_id, project_id, main_chat_id),
            HostId::Remote(_) => decode_chat_id(
                self.call_host(
                    host_id,
                    HostRequest::CreateChat {
                        project_id: project_id.map(str::to_owned),
                        main_chat_id: main_chat_id.map(str::to_owned),
                    },
                )
                .await?,
            ),
        }
    }

    pub fn move_chat_for_host(
        &self,
        host_id: HostId,
        source_project_id: &str,
        target_project_id: &str,
        chat_id: &str,
    ) -> AppResult<()> {
        match host_id {
            HostId::Local => {
                self.inner
                    .engine
                    .move_chat(source_project_id, target_project_id, chat_id)
            }
            HostId::Remote(_) => self
                .call_host_blocking(
                    host_id,
                    HostRequest::MoveChat {
                        project_id: source_project_id.to_owned(),
                        chat_id: chat_id.to_owned(),
                        target_project_id: target_project_id.to_owned(),
                    },
                )
                .map(|_| ()),
        }
    }

    pub async fn move_chat_on_host(
        &self,
        host_id: HostId,
        source_project_id: &str,
        target_project_id: &str,
        chat_id: &str,
    ) -> AppResult<()> {
        match host_id {
            HostId::Local => {
                self.inner
                    .engine
                    .move_chat(source_project_id, target_project_id, chat_id)
            }
            HostId::Remote(_) => self
                .call_host(
                    host_id,
                    HostRequest::MoveChat {
                        project_id: source_project_id.to_owned(),
                        chat_id: chat_id.to_owned(),
                        target_project_id: target_project_id.to_owned(),
                    },
                )
                .await
                .map(|_| ()),
        }
    }

    pub fn approve_subthread_for_host(
        &self,
        host_id: HostId,
        project_id: String,
        parent_chat_id: String,
        child_chat_id: String,
        allow_for_chat: bool,
    ) {
        if host_id.is_local() {
            self.inner.engine.approve_delegated_spawn_async(
                project_id,
                parent_chat_id,
                child_chat_id,
                allow_for_chat,
            );
            return;
        }
        let rt = self.clone();
        self.tokio_handle().spawn(async move {
            let _ = rt
                .call_host(
                    host_id,
                    HostRequest::ApproveSubthread {
                        project_id,
                        subthread_id: child_chat_id,
                    },
                )
                .await;
        });
    }

    pub fn decline_subthread_for_host(
        &self,
        host_id: HostId,
        project_id: String,
        parent_chat_id: String,
        child_chat_id: String,
    ) {
        if host_id.is_local() {
            self.inner.engine.decline_delegated_spawn_async(
                project_id,
                parent_chat_id,
                child_chat_id,
            );
            return;
        }
        let rt = self.clone();
        self.tokio_handle().spawn(async move {
            let _ = rt
                .call_host(
                    host_id,
                    HostRequest::DeclineSubthread {
                        project_id,
                        subthread_id: child_chat_id,
                    },
                )
                .await;
        });
    }

    pub fn cancel_subthread_for_host(
        &self,
        host_id: HostId,
        project_id: String,
        parent_chat_id: String,
        child_chat_id: String,
    ) {
        if host_id.is_local() {
            self.inner.engine.cancel_delegated_subthread_async(
                project_id,
                parent_chat_id,
                child_chat_id,
            );
            return;
        }
        let rt = self.clone();
        self.tokio_handle().spawn(async move {
            let _ = rt
                .call_host(
                    host_id,
                    HostRequest::CancelSubthread {
                        project_id,
                        subthread_id: child_chat_id,
                    },
                )
                .await;
        });
    }
}
