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

pub struct RewindChatArgs<'a> {
    pub host_id: HostId,
    pub project_id: &'a str,
    pub chat_id: &'a str,
    pub session_id: &'a str,
    pub turn_id: &'a str,
    pub restore_files: bool,
    pub message_id: Option<&'a str>,
}

pub struct RewindChatOutcome {
    pub summary: Option<String>,
    pub page: Option<sage_acp_store::AcpChatPage>,
    pub access_mode: Option<sage_acp_protocol::access_mode::SessionAccessMode>,
    pub pictures: AppResult<Vec<crate::runtime::Picture>>,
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

    pub fn rewind_chat_for_host(&self, args: RewindChatArgs<'_>) -> AppResult<RewindChatOutcome> {
        match args.host_id {
            HostId::Local => {
                let access_mode = self.turn_access(args.session_id, args.turn_id)?;
                let pictures = args.message_id.map_or(Ok(Vec::new()), |mid| {
                    self.pictures_sent_with_message(args.session_id, mid)
                });
                let (summary, page) = self.inner.engine.rewind_chat_to_turn(
                    args.project_id,
                    args.chat_id,
                    args.session_id,
                    args.turn_id,
                    args.restore_files,
                )?;
                Ok(RewindChatOutcome {
                    summary,
                    page,
                    access_mode,
                    pictures,
                })
            }
            HostId::Remote(_) => {
                let resp = self.call_host_blocking(
                    args.host_id,
                    HostRequest::RewindChat {
                        project_id: args.project_id.to_owned(),
                        chat_id: args.chat_id.to_owned(),
                        target_turn_id: args.turn_id.to_owned(),
                        restore_files: args.restore_files,
                        message_id: args.message_id.map(str::to_owned),
                    },
                )?;
                let (summary, access_mode, pictures) = match resp {
                    HostResponse::ChatRewound {
                        summary,
                        access_mode,
                        pictures,
                    } => {
                        let pics: Vec<crate::runtime::Picture> = pictures
                            .into_iter()
                            .filter_map(|p| {
                                sage_acp_protocol::intent::ImageMediaType::parse(&p.media_type)
                                    .map(|mt| (mt, p.bytes))
                            })
                            .collect();
                        (summary, access_mode, Ok(pics))
                    }
                    _ => (None, None, Ok(Vec::new())),
                };
                let page = self
                    .load_chat_page_with_cursor_for_host(
                        args.host_id,
                        args.project_id,
                        args.chat_id,
                        None,
                    )
                    .ok();
                Ok(RewindChatOutcome {
                    summary,
                    page,
                    access_mode,
                    pictures,
                })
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
                        allow_for_chat,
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
