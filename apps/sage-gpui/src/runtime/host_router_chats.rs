//! `HostId`-scoped chat lifecycle (`create`, `move`, `fork`, `rewind`) and delegated subthread routing.

use sage_core::error::{AppError, AppResult};
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{HostRequest, HostResponse};

use super::BackendRuntime;

fn decode_chat_id(resp: HostResponse) -> AppResult<String> {
    match resp {
        HostResponse::ChatId { chat_id } => Ok(chat_id),
        _ => Err(AppError::InvalidRequest("unexpected CreateChat".into())),
    }
}

impl BackendRuntime {
    pub fn fork_chat_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
        turn_id: &str,
    ) -> AppResult<String> {
        match host_id {
            HostId::Local => self
                .inner
                .engine
                .fork_chat_from_turn(project_id, chat_id, turn_id),
            HostId::Remote(_) => decode_chat_id(self.call_host_blocking(
                host_id,
                HostRequest::ForkChat {
                    project_id: project_id.to_owned(),
                    chat_id: chat_id.to_owned(),
                    through_turn_id: Some(turn_id.to_owned()),
                },
            )?),
        }
    }

    pub fn rewind_chat_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
        session_id: &str,
        turn_id: &str,
        restore_files: bool,
    ) -> AppResult<(Option<String>, Option<sage_acp_store::AcpChatPage>)> {
        match host_id {
            HostId::Local => self.inner.engine.rewind_chat_to_turn(
                project_id,
                chat_id,
                session_id,
                turn_id,
                restore_files,
            ),
            HostId::Remote(_) => {
                self.call_host_blocking(
                    host_id,
                    HostRequest::RewindChat {
                        project_id: project_id.to_owned(),
                        chat_id: chat_id.to_owned(),
                        target_turn_id: turn_id.to_owned(),
                    },
                )?;
                let page = self
                    .load_chat_page_with_cursor_for_host(host_id, project_id, chat_id, None)
                    .ok();
                Ok((None, page))
            }
        }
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
