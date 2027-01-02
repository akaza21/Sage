//! Chats, agent edits, and unsaved text of a project, read from the computer it is on.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sage_acp_protocol::contract::{SageChatId, SageProjectId, SageTurnId};
use sage_acp_store::{FileEdit, SentMessage, load_sent_messages};
use sage_core::error::{AppError, AppResult};
use sage_domain::editor::FileDiff;
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{
    HostRequest, ProjectOp, SessionOpRequest, SessionOpResponse as Reply,
};
use sage_host_runtime::edited_files::{EarlierWork, EditedLines};
use sage_workbench_store::{
    EditorBufferStore as _, ProjectChatSearchRequest, ProjectChatSearchResult, SearchedTexts,
    search_project_chats_cancellable,
};
use serde::de::DeserializeOwned;

use super::host_router_session::unexpected;
use super::remote_answers::unreadable;
use super::{BackendRuntime, ChatTurn};

pub(crate) type ChatTextMatches = (Vec<ProjectChatSearchResult>, SearchedTexts);

pub(crate) type EarlierWorks = (EarlierWork, EarlierWork);

fn invalid(error: impl std::fmt::Display) -> AppError {
    AppError::InvalidRequest(error.to_string())
}

impl BackendRuntime {
    pub(super) fn project_op<T: DeserializeOwned>(
        &self,
        host_id: HostId,
        project: ProjectOp,
    ) -> AppResult<T> {
        match self.session_op(host_id, SessionOpRequest::Project { project })? {
            Reply::Value { json } => serde_json::from_value(json).map_err(unreadable),
            _ => Err(unexpected()),
        }
    }

    pub fn ensure_chat_pinned_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<bool> {
        if host_id.is_local() {
            return self.inner.engine.ensure_chat_pinned(project_id, chat_id);
        }
        let op = ProjectOp::EnsureChatPinned {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
        };
        self.project_op(host_id, op)
    }

    pub fn search_chat_texts(
        &self,
        host_id: HostId,
        project_ids: Vec<String>,
        query: &str,
    ) -> AppResult<Vec<(String, ChatTextMatches)>> {
        self.search_chat_texts_cancellable(host_id, project_ids, query, None)
    }

    /// Searches chat texts cooperatively with cancellation and triggers background
    /// FTS catch-up whenever any project reports `SearchedTexts::Indexing` (#1427).
    pub fn search_chat_texts_cancellable(
        &self,
        host_id: HostId,
        project_ids: Vec<String>,
        query: &str,
        cancel: Option<&Arc<AtomicBool>>,
    ) -> AppResult<Vec<(String, ChatTextMatches)>> {
        if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return Ok(Vec::new());
        }
        if host_id.is_remote() {
            let project = ProjectOp::SearchChats {
                project_ids,
                query: query.to_owned(),
            };
            let Some(flag) = cancel.cloned() else {
                return self.project_op(host_id, project);
            };
            let req = HostRequest::SessionOp(SessionOpRequest::Project { project });
            let rt = self.clone();
            return self.tokio_handle().block_on(async move {
                let wait_cancel = async move {
                    while !flag.load(Ordering::Acquire) {
                        tokio::time::sleep(Duration::from_millis(15)).await;
                    }
                };
                tokio::select! {
                    biased;
                    () = wait_cancel => Ok(Vec::new()),
                    res = rt.call_host(host_id, req) => {
                        match res? {
                            sage_host_protocol::rpc::HostResponse::SessionOp(Reply::Value { json }) => {
                                serde_json::from_value(json).map_err(unreadable)
                            }
                            _ => Err(unexpected()),
                        }
                    }
                }
            });
        }
        let mut out = Vec::with_capacity(project_ids.len());
        for project_id in project_ids {
            if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                break;
            }
            let request = ProjectChatSearchRequest {
                project_id,
                project_generation: 0,
                expected_transition_epoch: 0,
                query: query.to_owned(),
            };
            let found = search_project_chats_cancellable(self.database(), &request, cancel)
                .map_or_else(
                    |_| (Vec::new(), SearchedTexts::Failed),
                    |found| (found.results, found.searched),
                );
            if found.1 == SearchedTexts::Indexing {
                self.inner
                    .engine
                    .spawn_chat_search_catchup(request.project_id.clone());
            }
            out.push((request.project_id, found));
        }
        Ok(out)
    }

    pub fn file_edits(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        count: usize,
    ) -> AppResult<Vec<FileEdit>> {
        let host_id = self.host_for_project(project_id);
        if host_id.is_local() {
            return self.inner.engine.file_edits(project_id, resource, count);
        }
        let op = ProjectOp::FileEdits {
            project_id: project_id.to_owned(),
            resource: resource.clone(),
            count,
        };
        self.project_op(host_id, op)
    }

    pub fn chat_diff(
        &self,
        project_id: &str,
        turn: &ChatTurn,
        resource: &ResourceRef,
        git: AppResult<FileDiff>,
    ) -> (AppResult<FileDiff>, bool) {
        let host_id = self.host_for_project(project_id);
        if host_id.is_local() {
            return self.inner.engine.chat_diff(project_id, turn, resource, git);
        }
        let (chat_id, turn_id) = turn.clone();
        let op = ProjectOp::ChatEdits {
            project_id: project_id.to_owned(),
            chat_id,
            turn_id,
            resource: resource.clone(),
            git: sage_host_runtime::git_shows(&git),
        };
        match self.project_op::<Option<FileDiff>>(host_id, op) {
            Ok(Some(diff)) => (Ok(diff), true),
            Ok(None) => (git, false),
            Err(error) => {
                tracing::warn!(%error, "the edits saved with a remote chat were not read");
                (git, false)
            }
        }
    }

    pub fn uncommitted_agent_edits(
        &self,
        project_id: &str,
        root_id: &str,
        changed: &HashSet<String>,
    ) -> AppResult<Vec<(String, FileEdit)>> {
        let host_id = self.host_for_project(project_id);
        if host_id.is_local() {
            let engine = &self.inner.engine;
            return engine.uncommitted_agent_edits(project_id, root_id, changed);
        }
        let op = ProjectOp::UncommittedAgentEdits {
            project_id: project_id.to_owned(),
            root_id: root_id.to_owned(),
            changed: changed.iter().cloned().collect(),
        };
        self.project_op(host_id, op)
    }

    pub fn edited_lines(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<Vec<EditedLines>> {
        if host_id.is_local() {
            return self.inner.engine.edited_lines(project_id, chat_id);
        }
        let op = ProjectOp::EditedLines {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
        };
        self.project_op(host_id, op)
    }

    pub fn remote_earlier_edits(
        &self,
        host_id: HostId,
        project: &SageProjectId,
        chat: &SageChatId,
        oldest_turn: &SageTurnId,
    ) -> AppResult<EarlierWorks> {
        let op = ProjectOp::EarlierEdits {
            project_id: project.as_str().to_owned(),
            chat_id: chat.as_str().to_owned(),
            oldest_turn: oldest_turn.as_str().to_owned(),
        };
        self.project_op(host_id, op)
    }

    pub fn sent_messages(
        &self,
        host_id: HostId,
        project: &SageProjectId,
        chat: &SageChatId,
    ) -> AppResult<Vec<SentMessage>> {
        if host_id.is_local() {
            return load_sent_messages(self.database(), project, chat).map_err(invalid);
        }
        let op = ProjectOp::SentMessages {
            project_id: project.as_str().to_owned(),
            chat_id: chat.as_str().to_owned(),
        };
        self.project_op(host_id, op)
    }

    pub(super) fn first_and_latest_prompts(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<(Option<String>, Vec<String>)> {
        if host_id.is_local() {
            let project = SageProjectId::parse(project_id).map_err(invalid)?;
            let chat = SageChatId::parse(chat_id).map_err(invalid)?;
            return sage_acp_store::load_first_and_latest_prompts(self.database(), &project, &chat)
                .map_err(invalid);
        }
        let op = ProjectOp::FirstAndLatestPrompts {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
        };
        self.project_op(host_id, op)
    }

    pub fn unsaved_editor_files(
        &self,
        host_id: HostId,
        project_ids: Vec<String>,
    ) -> AppResult<HashMap<String, Vec<ResourceRef>>> {
        if host_id.is_remote() {
            let listed: Vec<_> =
                self.project_op(host_id, ProjectOp::UnsavedFiles { project_ids })?;
            return Ok(listed.into_iter().collect());
        }
        let files = project_ids.into_iter().map(|project_id| {
            let files = self.database().unsaved_editor_files(&project_id)?;
            Ok((project_id, files))
        });
        files.collect()
    }

    pub fn close_terminal_project(&self, host_id: HostId, project_id: &str) {
        if host_id.is_local() {
            if let Ok(project) = SageProjectId::parse(project_id) {
                let _ = self.inner.engine.terminals().close_project(&project);
            }
            return;
        }
        let project = ProjectOp::CloseTerminals {
            project_id: project_id.to_owned(),
        };
        let request = HostRequest::SessionOp(SessionOpRequest::Project { project });
        let rt = self.clone();
        self.tokio_handle().spawn(async move {
            if let Err(error) = rt.call_host(host_id, request).await {
                tracing::warn!(%error, "terminals of a remote project were not closed");
            }
        });
    }
}
