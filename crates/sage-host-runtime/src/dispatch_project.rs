//! Requests of a remote window about the chats and files of a project.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use sage_acp_protocol::contract::{
    RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId,
};
use sage_core::error::{AppError, AppResult};
use sage_host_protocol::rpc::{HostRpcError, ProjectOp, SessionOpResponse};
use sage_workbench_store::{
    EditorBufferStore as _, ProjectChatSearchRequest, SearchedTexts, catchup_project_chat_search,
    search_project_chats_cancellable,
};

use crate::acp_session::invalid_request;
use crate::edited_files::{EarlierWork, EditedFiles, EditedLines, edited_files_in_turns};
use crate::git_wire_repository::sent;
use crate::local_engine::{LocalHostEngine, map_app_error};

const MAX_CHAT_SEARCH: Duration = Duration::from_secs(2);
const MAX_EDITS: usize = 200;
const MAX_EARLIER_FILES: usize = 2000;
const MAX_EARLIER_SUBAGENTS: usize = 500;

fn chat_ids(project_id: &str, chat_id: &str) -> AppResult<(SageProjectId, SageChatId)> {
    let project = SageProjectId::parse(project_id).map_err(invalid_request)?;
    let chat = SageChatId::parse(chat_id).map_err(invalid_request)?;
    Ok((project, chat))
}

fn answer<T: serde::Serialize>(result: AppResult<T>) -> Result<SessionOpResponse, HostRpcError> {
    sent(result).map(|json| SessionOpResponse::Value { json })
}

impl LocalHostEngine {
    /// Spawns a deduplicated background FTS catch-up worker for `project_id` so backlogged
    /// projects converge in bounded 512-item batches after `SearchedTexts::Indexing` (#1427).
    pub fn spawn_chat_search_catchup(&self, project_id: String) {
        if self.inner.is_quitting.load(Ordering::Acquire) {
            return;
        }
        {
            let mut active = sage_core::sync::lock(&self.inner.search_catchup_in_flight);
            if !active.insert(project_id.clone()) {
                return;
            }
        }
        struct CatchupGuard {
            inner: Arc<crate::local_engine::EngineInner>,
            project_id: String,
        }
        impl Drop for CatchupGuard {
            fn drop(&mut self) {
                sage_core::sync::lock(&self.inner.search_catchup_in_flight)
                    .remove(&self.project_id);
            }
        }
        let guard = CatchupGuard {
            inner: Arc::clone(&self.inner),
            project_id: project_id.clone(),
        };
        let engine = self.clone();
        self.tokio_handle().spawn_blocking(move || {
            let _guard = guard;
            while !engine.inner.is_quitting.load(Ordering::Acquire) {
                match catchup_project_chat_search(engine.database(), &project_id, 0) {
                    Ok(progress) if progress.complete => break,
                    Ok(_) => std::thread::yield_now(),
                    Err(error) => {
                        tracing::warn!(%error, project_id = %project_id, "background chat search catch-up stopped");
                        break;
                    }
                }
            }
        });
    }

    pub(crate) fn handle_project_op(
        &self,
        op: ProjectOp,
    ) -> Result<SessionOpResponse, HostRpcError> {
        let database = self.database();
        match op {
            ProjectOp::EnsureChatPinned {
                project_id,
                chat_id,
            } => answer(self.ensure_chat_pinned(&project_id, &chat_id)),
            ProjectOp::SearchChats { project_ids, query } => {
                let started = Instant::now();
                let cancel = Arc::new(AtomicBool::new(false));
                let found = project_ids.into_iter().map(|project_id| {
                    if self.inner.is_quitting.load(Ordering::Acquire)
                        || started.elapsed() > MAX_CHAT_SEARCH
                    {
                        cancel.store(true, Ordering::Release);
                        return (project_id, (Vec::new(), SearchedTexts::OutOfTime));
                    }
                    let request = ProjectChatSearchRequest {
                        project_id,
                        project_generation: 0,
                        expected_transition_epoch: 0,
                        query: query.clone(),
                    };
                    let found = search_project_chats_cancellable(database, &request, Some(&cancel))
                        .map_or_else(
                            |_| (Vec::new(), SearchedTexts::Failed),
                            |found| (found.results, found.searched),
                        );
                    if found.1 == SearchedTexts::Indexing {
                        self.spawn_chat_search_catchup(request.project_id.clone());
                    }
                    (request.project_id, found)
                });
                answer(Ok(found.collect::<Vec<_>>()))
            }
            ProjectOp::FileEdits {
                project_id,
                resource,
                count,
            } => answer(self.file_edits(&project_id, &resource, count.min(MAX_EDITS))),
            ProjectOp::ChatEdits {
                project_id,
                chat_id,
                turn_id,
                resource,
                git,
            } => {
                let turn = (chat_id, turn_id);
                answer(self.saved_chat_diff(&project_id, &turn, &resource, git))
            }
            ProjectOp::UncommittedAgentEdits {
                project_id,
                root_id,
                changed,
            } => {
                let changed: HashSet<String> = changed.into_iter().collect();
                answer(self.uncommitted_agent_edits(&project_id, &root_id, &changed))
            }
            ProjectOp::EarlierEdits {
                project_id,
                chat_id,
                oldest_turn,
            } => {
                let edits = || {
                    let (project, chat) = chat_ids(&project_id, &chat_id)?;
                    let oldest = SageTurnId::parse(&oldest_turn).map_err(invalid_request)?;
                    let in_oldest = self.edits_in_turn(&project, &oldest)?;
                    let before = self.edits_before(&project, &chat, &oldest)?;
                    let bounded = |mut work: EarlierWork| {
                        work.files.truncate(MAX_EARLIER_FILES);
                        work.subagents.truncate(MAX_EARLIER_SUBAGENTS);
                        work
                    };
                    Ok((bounded(in_oldest), bounded(before)))
                };
                answer(edits())
            }
            ProjectOp::EditedLines {
                project_id,
                chat_id,
            } => answer(self.edited_lines(&project_id, &chat_id)),
            ProjectOp::SentMessages {
                project_id,
                chat_id,
            } => {
                let (project, chat) = chat_ids(&project_id, &chat_id).map_err(map_app_error)?;
                let messages = sage_acp_store::load_sent_messages(database, &project, &chat);
                answer(messages.map_err(invalid_request))
            }
            ProjectOp::FirstAndLatestPrompts {
                project_id,
                chat_id,
            } => {
                let (project, chat) = chat_ids(&project_id, &chat_id).map_err(map_app_error)?;
                let prompts =
                    sage_acp_store::load_first_and_latest_prompts(database, &project, &chat);
                answer(prompts.map_err(invalid_request))
            }
            ProjectOp::UnsavedFiles { project_ids } => {
                let files = project_ids.into_iter().map(|project_id| {
                    let files = database.unsaved_editor_files(&project_id)?;
                    Ok::<_, AppError>((project_id, files))
                });
                answer(files.collect::<AppResult<Vec<_>>>())
            }
            ProjectOp::CloseTerminals { project_id } => {
                self.close_project_terminals(&project_id);
                Ok(SessionOpResponse::Done)
            }
        }
    }

    pub fn edited_lines(&self, project_id: &str, chat_id: &str) -> AppResult<Vec<EditedLines>> {
        let files = sage_acp_store::edited_files_of_chat(self.database(), project_id, chat_id);
        let files = files.map_err(invalid_request)?;
        Ok(files.into_iter().filter_map(EditedLines::count).collect())
    }

    pub fn child_states_in_turn(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        session: &SageAgentSessionId,
        epoch: RuntimeEpoch,
        turn: &SageTurnId,
    ) -> AppResult<Vec<sage_acp_store::RecordedChildState>> {
        sage_acp_store::turn_child_states(self.database(), project, chat, session, epoch, turn)
            .map_err(invalid_request)
    }

    pub fn edits_in_turn(
        &self,
        project: &SageProjectId,
        turn: &SageTurnId,
    ) -> AppResult<EarlierWork> {
        let items = sage_acp_store::load_oldest_turn_edits(self.database(), project, turn);
        let items = items.map_err(invalid_request)?;
        let mut work = EarlierWork::default();
        work.add_subagents(&items);
        work.files = edited_files_in_turns([items.as_slice()]);
        Ok(work)
    }

    pub fn edits_before(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        turn: &SageTurnId,
    ) -> AppResult<EarlierWork> {
        let (mut edited, mut work) = (EditedFiles::default(), EarlierWork::default());
        let add = |items: &[_]| {
            edited.add_turn(items);
            work.add_subagents(items);
        };
        sage_acp_store::visit_edits_before(self.database(), (project, chat), turn, add)
            .map_err(invalid_request)?;
        work.files = edited.into_changes();
        Ok(work)
    }
}
