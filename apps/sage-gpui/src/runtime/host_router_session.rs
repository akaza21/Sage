//! `HostId`-scoped session work: access, goals, background tasks, subagent messages, sign-in.

use sage_acp_core::{BackgroundTerminal, GoalAction, TerminalAction};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::intent::ImageMediaType;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_service::ChildTranscriptRead;
use sage_core::error::{AppError, AppResult};
use sage_core::sync::lock;
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{
    HarnessLogin, HostRequest, HostResponse, LoginCode, RemoteChatPage, SessionOpRequest as Op,
    SessionOpResponse as Reply, WireGoalChange,
};
use sage_host_runtime::{HarnessSignInAction, is_one_time_code, login_link};

use super::remote_hosts::RemoteChatAccess;
use super::{BackendRuntime, Picture};

const MAX_KEPT_ACCESS_MODES: usize = 512;

pub(super) fn unexpected() -> AppError {
    AppError::InvalidRequest("The other host gave an answer Sage does not know.".into())
}

impl BackendRuntime {
    pub(super) fn session_op(&self, host_id: HostId, op: Op) -> AppResult<Reply> {
        self.tokio_handle()
            .block_on(self.session_op_async(host_id, op))
    }

    pub(super) async fn session_op_async(&self, host_id: HostId, op: Op) -> AppResult<Reply> {
        match self.call_host(host_id, HostRequest::SessionOp(op)).await? {
            HostResponse::SessionOp(reply) => Ok(reply),
            _ => Err(unexpected()),
        }
    }

    pub fn rename_chat_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
        title: &str,
    ) -> AppResult<()> {
        if host_id.is_local() {
            return self.inner.engine.rename_chat(project_id, chat_id, title);
        }
        let op = Op::RenameChat {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            title: title.to_owned(),
        };
        self.session_op(host_id, op).map(drop)
    }

    pub fn toggle_pin_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<()> {
        if host_id.is_local() {
            return self.inner.engine.toggle_pin_chat(project_id, chat_id);
        }
        let op = Op::TogglePin {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
        };
        self.session_op(host_id, op).map(drop)
    }

    pub fn save_remote_access_mode(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
        binding_id: Option<&str>,
        access_mode: SessionAccessMode,
    ) -> AppResult<()> {
        let op = Op::SetAccessMode {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            binding_id: binding_id.map(str::to_owned),
            access_mode,
        };
        self.session_op(host_id, op)?;
        let access = RemoteChatAccess {
            mode: Some(access_mode),
            binding_id: binding_id.map(str::to_owned),
        };
        self.keep_remote_chat_access(chat_id, access);
        Ok(())
    }

    pub(crate) fn chat_page_from_wire(
        &self,
        page: RemoteChatPage,
    ) -> serde_json::Result<sage_acp_store::AcpChatPage> {
        let access = RemoteChatAccess {
            mode: page.access_mode,
            binding_id: page.access_binding_id,
        };
        self.keep_remote_chat_access(&page.chat_id, access);
        serde_json::from_value(page.page_json)
    }

    fn keep_remote_chat_access(&self, chat_id: &str, access: RemoteChatAccess) {
        let mut kept = lock(&self.inner.remote_hosts.chat_access);
        if kept.len() >= MAX_KEPT_ACCESS_MODES
            && !kept.contains_key(chat_id)
            && let Some(other) = kept.keys().next().cloned()
        {
            kept.remove(&other);
        }
        kept.insert(chat_id.to_owned(), access);
    }

    pub(crate) fn remote_chat_access(&self, chat_id: &str) -> Option<RemoteChatAccess> {
        lock(&self.inner.remote_hosts.chat_access)
            .get(chat_id)
            .cloned()
    }

    pub(crate) fn saved_access_mode_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
        binding: &str,
    ) -> Option<SessionAccessMode> {
        if host_id.is_local() {
            let engine = &self.inner.engine;
            return engine.saved_access_mode(project_id, chat_id, binding);
        }
        self.remote_chat_access(chat_id)?.mode
    }

    pub fn change_goal(
        &self,
        project_id: String,
        chat_id: String,
        session_id: String,
        change: WireGoalChange,
    ) -> AppResult<()> {
        let host_id = self.host_for_project(&project_id);
        if host_id.is_local() {
            let action = match change {
                WireGoalChange::Pause => GoalAction::PauseExisting,
                WireGoalChange::Clear => GoalAction::ClearExisting,
            };
            let engine = &self.inner.engine;
            engine.mutate_goal_async(project_id, chat_id, session_id, action);
            return Ok(());
        }
        let op = Op::ChangeGoal {
            project_id,
            chat_id,
            session_id,
            change,
        };
        self.session_op(host_id, op).map(drop)
    }

    pub fn stop_session_activity(&self, owner: RuntimeOwner, activity_key: &str) -> AppResult<()> {
        let host_id = self.host_for_project(owner.project_id.as_str());
        if host_id.is_local() {
            return self.inner.engine.stop_session_activity(owner, activity_key);
        }
        let activity_key = activity_key.to_owned();
        let op = Op::StopActivity {
            owner,
            activity_key,
        };
        self.session_op(host_id, op).map(drop)
    }

    pub fn list_background_terminals(
        &self,
        owner: RuntimeOwner,
    ) -> Option<Vec<BackgroundTerminal>> {
        let host_id = self.host_for_project(owner.project_id.as_str());
        if host_id.is_local() {
            let engine = &self.inner.engine;
            return engine
                .background_terminals(owner, TerminalAction::List)
                .ok();
        }
        match self.session_op(host_id, Op::ListBackgroundTerminals { owner }) {
            Ok(Reply::BackgroundTerminals(listed)) => Some(
                listed
                    .into_iter()
                    .map(|terminal| BackgroundTerminal {
                        handle: terminal.handle,
                        command: terminal.command,
                        cwd: terminal.cwd,
                    })
                    .collect(),
            ),
            _ => None,
        }
    }

    pub fn stop_background_terminal(&self, owner: RuntimeOwner, handle: String) -> AppResult<()> {
        let host_id = self.host_for_project(owner.project_id.as_str());
        if host_id.is_local() {
            let stopped = self
                .inner
                .engine
                .background_terminals(owner, TerminalAction::Stop(handle));
            return stopped
                .map(drop)
                .map_err(|_| AppError::InvalidRequest("The agent did not stop this task.".into()));
        }
        self.session_op(host_id, Op::StopBackgroundTerminal { owner, handle })
            .map(drop)
    }

    pub fn read_child_transcript(
        &self,
        owner: RuntimeOwner,
        item_id: String,
        child_thread_id: String,
    ) -> Result<ChildTranscriptRead, String> {
        let host_id = self.host_for_project(owner.project_id.as_str());
        if host_id.is_local() {
            let engine = &self.inner.engine;
            return engine
                .read_child_transcript(owner, item_id, child_thread_id)
                .map_err(|error| error.to_string());
        }
        let op = Op::ReadChildTranscript {
            owner,
            item_id,
            child_thread_id,
        };
        match self.session_op(host_id, op) {
            Ok(Reply::ChildTranscript(snapshot)) => Ok(ChildTranscriptRead::Current(snapshot)),
            Ok(Reply::ChildTranscriptTooLarge) => Ok(ChildTranscriptRead::TooLarge),
            Ok(_) => Err(unexpected().public_message()),
            Err(error) => Err(error.public_message()),
        }
    }

    pub fn sent_turn(
        &self,
        host_id: HostId,
        session_id: &str,
        turn_id: &str,
        message_id: &str,
    ) -> AppResult<(Option<SessionAccessMode>, Vec<Picture>)> {
        if host_id.is_local() {
            let pictures = self.pictures_sent_with_message(session_id, message_id)?;
            return Ok((self.turn_access(session_id, turn_id)?, pictures));
        }
        let op = Op::ReadSentTurn {
            session_id: session_id.to_owned(),
            turn_id: turn_id.to_owned(),
            message_id: message_id.to_owned(),
        };
        let Reply::SentTurn {
            access_mode,
            pictures,
        } = self.session_op(host_id, op)?
        else {
            return Err(unexpected());
        };
        let pictures = pictures.into_iter().map(|picture| {
            let media_type = ImageMediaType::parse(&picture.media_type).ok_or_else(unexpected)?;
            Ok((media_type, picture.bytes))
        });
        Ok((access_mode, pictures.collect::<AppResult<_>>()?))
    }

    pub fn start_harness_sign_in(
        &self,
        host_id: HostId,
        harness_id: &str,
    ) -> AppResult<HarnessSignInAction> {
        if host_id.is_local() {
            return self.inner.engine.start_harness_sign_in(harness_id);
        }
        let harness_id = harness_id.to_owned();
        match self.session_op(host_id, Op::StartHarnessSignIn { harness_id })? {
            Reply::HarnessSignedIn => Ok(HarnessSignInAction::Authenticated),
            Reply::RunInTerminal { command, hint } => {
                Ok(HarnessSignInAction::RunInTerminal { command, hint })
            }
            _ => Err(unexpected()),
        }
    }

    /// `None` when the agent was signed in already.
    pub async fn start_harness_login(
        &self,
        host_id: HostId,
        harness_id: &str,
    ) -> AppResult<Option<HarnessLogin>> {
        let asked = harness_id.to_owned();
        match self
            .session_op_async(host_id, Op::StartHarnessLogin { harness_id: asked })
            .await?
        {
            Reply::HarnessSignedIn => Ok(None),
            Reply::HarnessLogin(login)
                if login.one_time_code.as_deref().is_none_or(is_one_time_code) =>
            {
                let link = login_link(harness_id, &login.link).ok_or_else(unexpected)?;
                Ok(Some(HarnessLogin { link, ..login }))
            }
            _ => Err(unexpected()),
        }
    }

    pub async fn finish_harness_login(
        &self,
        host_id: HostId,
        login_id: String,
        code: Option<LoginCode>,
    ) -> AppResult<()> {
        self.session_op_async(host_id, Op::FinishHarnessLogin { login_id, code })
            .await
            .map(drop)
    }

    pub async fn cancel_harness_login(&self, host_id: HostId, login_id: String) -> AppResult<()> {
        self.session_op_async(host_id, Op::CancelHarnessLogin { login_id })
            .await
            .map(drop)
    }
}
