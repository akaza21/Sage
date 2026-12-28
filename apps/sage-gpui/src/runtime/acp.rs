//! Thin delegating facade for ACP turns, permissions, fork/rewind, delegation, slash commands,
//! access mode, agent edits, and sent-picture inspection.

use std::sync::Arc;
use std::time::Duration;

use sage_acp_core::{
    BackgroundTerminal, GoalAction, GoalCommand, NativeRpcReply, Prompt, TerminalAction,
};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::RuntimeEpoch;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_protocol::session_control::SessionControl;
use sage_acp_service::{
    ChildTranscriptRead, ChildTranscriptReadError, PermissionDecisionIntent, SubthreadView,
    TerminalsError,
};
use sage_acp_store::{AcpChatPage, OpenRequest, TurnPageCursor};
use sage_core::error::{AppError, AppResult};
use sage_domain::harness::ModelOption;
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::HostRequest;

use super::{
    BackendRuntime, Picture, SaveFirst, SendPromptRequest, SlashCommandEntry, SteerTurnRequest,
};

impl BackendRuntime {
    pub fn synced_acp_project_id(&self) -> Option<String> {
        self.inner.engine.synced_acp_project_id()
    }

    pub fn load_chat_page(&self, project_id: &str, chat_id: &str) -> AppResult<AcpChatPage> {
        self.load_chat_page_with_cursor_for_host(
            self.host_for_project(project_id),
            project_id,
            chat_id,
            None,
        )
    }

    pub fn load_chat_page_with_cursor(
        &self,
        project_id: &str,
        chat_id: &str,
        cursor: Option<TurnPageCursor>,
    ) -> AppResult<AcpChatPage> {
        self.load_chat_page_with_cursor_for_host(
            self.host_for_project(project_id),
            project_id,
            chat_id,
            cursor,
        )
    }

    pub fn set_chat_page_load_delay(&self, delay: Option<Duration>) {
        self.inner.engine.set_chat_page_load_delay(delay);
    }

    pub fn chat_page_load_delay(&self) -> Option<Duration> {
        self.inner.engine.chat_page_load_delay()
    }

    pub fn cancel_pending_send(&self, chat_id: &str) -> bool {
        self.inner.engine.cancel_pending_send(chat_id)
    }

    pub fn is_send_in_flight(&self, chat_id: &str) -> bool {
        self.inner.engine.is_send_in_flight(chat_id)
    }

    pub fn send_prompt_async(&self, req: SendPromptRequest, save_first: SaveFirst) {
        self.inner.engine.send_prompt_async(req, save_first);
    }

    pub fn steer_turn_async(&self, req: SteerTurnRequest, save_first: SaveFirst) {
        self.inner.engine.steer_turn_async(req, save_first);
    }

    pub fn cancel_turn(
        &self,
        project_id: &str,
        chat_id: &str,
        session_id: &str,
        turn_id: &str,
        binding_id: &str,
    ) -> AppResult<()> {
        self.inner
            .engine
            .cancel_turn(project_id, chat_id, session_id, turn_id, binding_id)
    }

    pub fn cancel_turn_async(
        &self,
        project_id: String,
        chat_id: String,
        session_id: String,
        turn_id: String,
        binding_id: String,
    ) {
        self.inner
            .engine
            .cancel_turn_async(project_id, chat_id, session_id, turn_id, binding_id);
    }

    pub fn resolve_permission(&self, intent: PermissionDecisionIntent) -> AppResult<()> {
        self.inner.engine.resolve_permission(intent)
    }

    pub fn mutate_goal_async(
        &self,
        project_id: String,
        chat_id: String,
        session_id: String,
        action: GoalAction,
    ) {
        self.inner
            .engine
            .mutate_goal_async(project_id, chat_id, session_id, action);
    }

    pub fn build_goal_command_prompt(goal_cmd: &GoalCommand) -> AppResult<Prompt> {
        sage_host_runtime::build_goal_command_prompt(goal_cmd)
    }

    pub fn open_requests(&self) -> AppResult<Arc<[OpenRequest]>> {
        self.inner.engine.open_requests()
    }

    pub fn holds_sends(&self, chat_id: &str) -> bool {
        self.inner.engine.holds_sends(chat_id)
    }

    pub fn fork_chat_from_turn(
        &self,
        project_id: &str,
        chat_id: &str,
        turn_id: &str,
    ) -> AppResult<String> {
        self.inner
            .engine
            .fork_chat_from_turn(project_id, chat_id, turn_id)
    }

    pub fn rewind_chat_to_turn(
        &self,
        project_id: &str,
        chat_id: &str,
        session_id: &str,
        turn_id: &str,
        restore_files: bool,
    ) -> AppResult<(Option<String>, Option<AcpChatPage>)> {
        self.inner.engine.rewind_chat_to_turn(
            project_id,
            chat_id,
            session_id,
            turn_id,
            restore_files,
        )
    }

    pub fn models_for_harness(&self, harness_id: &str) -> Vec<ModelOption> {
        self.inner.engine.models_for_harness(harness_id)
    }

    pub fn known_models_for_harness(&self, harness_id: &str) -> Vec<ModelOption> {
        self.inner.engine.known_models_for_harness(harness_id)
    }

    pub fn live_commands_revision(
        &self,
        project_id: Option<&str>,
        chat_id: Option<&str>,
        session_id: Option<&str>,
        runtime_epoch: Option<RuntimeEpoch>,
    ) -> u64 {
        self.inner
            .engine
            .live_commands_revision(project_id, chat_id, session_id, runtime_epoch)
    }

    pub fn slash_commands_for_composer(
        &self,
        project_id: Option<&str>,
        chat_id: Option<&str>,
        session_id: Option<&str>,
        runtime_epoch: Option<RuntimeEpoch>,
        harness_id: &str,
    ) -> Vec<SlashCommandEntry> {
        self.inner.engine.slash_commands_for_composer(
            project_id,
            chat_id,
            session_id,
            runtime_epoch,
            harness_id,
        )
    }

    pub fn turn_access(
        &self,
        session_id: &str,
        turn_id: &str,
    ) -> AppResult<Option<SessionAccessMode>> {
        self.inner.engine.turn_access(session_id, turn_id)
    }

    pub fn resolve_delegated_access_mode(
        &self,
        project_id: &str,
        chat_id: &str,
        binding_id: &str,
        requested: Option<SessionAccessMode>,
    ) -> AppResult<SessionAccessMode> {
        self.inner
            .engine
            .resolve_delegated_access_mode(project_id, chat_id, binding_id, requested)
    }

    pub fn begin_access_mode_update(
        &self,
        project_id: &str,
        chat_id: &str,
        binding_id: Option<&str>,
        mode: SessionAccessMode,
    ) -> u64 {
        self.inner
            .engine
            .begin_access_mode_update(project_id, chat_id, binding_id, mode)
    }

    pub fn persist_chat_access_mode_if_current(
        &self,
        project_id: &str,
        chat_id: &str,
        binding_id: Option<&str>,
        mode: SessionAccessMode,
        seq: u64,
    ) -> AppResult<bool> {
        if self.host_for_project(project_id).is_remote() {
            return Ok(true);
        }
        self.inner
            .engine
            .persist_chat_access_mode_if_current(project_id, chat_id, binding_id, mode, seq)
    }

    pub fn set_chat_access_mode(
        &self,
        project_id: &str,
        chat_id: &str,
        binding_id: Option<&str>,
        mode: SessionAccessMode,
    ) -> AppResult<()> {
        if self.host_for_project(project_id).is_remote() {
            return Ok(());
        }
        self.inner
            .engine
            .set_chat_access_mode(project_id, chat_id, binding_id, mode)
    }

    pub fn resolve_harness_turn_access(
        &self,
        owner: &RuntimeOwner,
    ) -> Option<(SessionAccessMode, Option<&'static str>)> {
        if self.host_for_project(owner.project_id.as_str()).is_remote() {
            return None;
        }
        self.inner.engine.resolve_harness_turn_access(owner)
    }

    pub fn list_delegated_subthreads(
        &self,
        project_id: &str,
        parent_chat_id: &str,
    ) -> Vec<SubthreadView> {
        if self.host_for_project(project_id).is_remote() {
            return Vec::new();
        }
        self.inner
            .engine
            .list_delegated_subthreads(project_id, parent_chat_id)
    }

    pub fn load_delegated_subthreads(
        &self,
        project_id: &str,
        parent_chat_id: &str,
    ) -> AppResult<Vec<SubthreadView>> {
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .load_delegated_subthreads(project_id, parent_chat_id),
            host => self.remote_load_delegated_subthreads(host, project_id, parent_chat_id),
        }
    }

    pub fn approve_delegated_spawn_async(
        &self,
        project_id: String,
        parent_chat_id: String,
        child_chat_id: String,
        allow_for_chat: bool,
    ) {
        let host = self.host_for_project(&project_id);
        if host.is_remote() {
            return self.spawn_remote_subthread_action(
                host,
                HostRequest::ApproveSubthread {
                    project_id,
                    subthread_id: child_chat_id,
                },
            );
        }
        self.inner.engine.approve_delegated_spawn_async(
            project_id,
            parent_chat_id,
            child_chat_id,
            allow_for_chat,
        );
    }

    pub fn decline_delegated_spawn_async(
        &self,
        project_id: String,
        parent_chat_id: String,
        child_chat_id: String,
    ) {
        let host = self.host_for_project(&project_id);
        if host.is_remote() {
            return self.spawn_remote_subthread_action(
                host,
                HostRequest::DeclineSubthread {
                    project_id,
                    subthread_id: child_chat_id,
                },
            );
        }
        self.inner
            .engine
            .decline_delegated_spawn_async(project_id, parent_chat_id, child_chat_id);
    }

    pub fn cancel_delegated_subthread_async(
        &self,
        project_id: String,
        parent_chat_id: String,
        child_chat_id: String,
    ) {
        let host = self.host_for_project(&project_id);
        if host.is_remote() {
            return self.spawn_remote_subthread_action(
                host,
                HostRequest::CancelSubthread {
                    project_id,
                    subthread_id: child_chat_id,
                },
            );
        }
        self.inner.engine.cancel_delegated_subthread_async(
            project_id,
            parent_chat_id,
            child_chat_id,
        );
    }

    pub fn read_child_transcript(
        &self,
        owner: RuntimeOwner,
        item_id: String,
        child_thread_id: String,
    ) -> Result<ChildTranscriptRead, ChildTranscriptReadError> {
        self.inner
            .engine
            .read_child_transcript(owner, item_id, child_thread_id)
    }

    pub fn stop_session_activity(&self, owner: RuntimeOwner, activity_key: &str) -> AppResult<()> {
        self.inner.engine.stop_session_activity(owner, activity_key)
    }

    pub fn control_mcp_servers(
        &self,
        harness_id: &str,
        control: SessionControl,
    ) -> Result<NativeRpcReply, String> {
        self.inner
            .engine
            .control_mcp_servers(harness_id, control)
            .map_err(|error| match error {
                AppError::InvalidRequest(message) => message,
                error => error.to_string(),
            })
    }

    pub fn background_terminals(
        &self,
        owner: RuntimeOwner,
        action: TerminalAction,
    ) -> Result<Vec<BackgroundTerminal>, TerminalsError> {
        self.inner.engine.background_terminals(owner, action)
    }

    pub fn pictures_sent_with_message(
        &self,
        session_id: &str,
        message_id: &str,
    ) -> AppResult<Vec<Picture>> {
        self.inner
            .engine
            .pictures_sent_with_message(session_id, message_id)
    }
}
