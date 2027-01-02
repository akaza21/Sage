//! `HostId`-scoped thread listing, summaries, subagents, selection metadata, and read marks (`#1396`, `#1397`).

#[path = "host_router_threads_wire.rs"]
pub(super) mod wire;

use std::collections::HashSet;

use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_protocol::session_config::SessionConfig;
use sage_acp_service::SubthreadView;
use sage_acp_store::{
    AcpChatPage, ChatSession, ListedThread, StoreError, ThreadChat, ThreadMember,
    ThreadSummaryCursor, list_threads, load_thread_members, turn_started_since,
};
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::HostRequest;
use sage_workbench_store::{ChatReadMark, UnsentWorkRow, chat_tab_exists};

pub use self::wire::listed_threads_from_bootstrap;
pub(crate) use self::wire::split_side_threads;
use self::wire::{decode_subthreads, decode_thread_members, parse_sending_mark};
use super::BackendRuntime;
use super::read_error;

pub enum ThreadSummarySource {
    Local(Vec<ThreadChat>),
    Remote(Box<AcpChatPage>),
}

pub struct ThreadSummaryInputs {
    pub source: ThreadSummarySource,
    pub delegated_subagents: Vec<SubthreadView>,
}

pub struct CarriedSummaryInputs {
    pub first_prompt: Option<String>,
    pub latest_prompts: Vec<String>,
    pub source: ThreadSummarySource,
}

pub struct ChatSelectionMeta {
    pub session: Result<Option<ChatSession>, StoreError>,
    pub restored_config: Option<SessionConfig>,
}

impl Default for ChatSelectionMeta {
    fn default() -> Self {
        Self {
            session: Ok(None),
            restored_config: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadListPageResult {
    pub threads: Vec<ListedThread>,
    pub missing_ids: Vec<String>,
    pub next_cursor: Option<ThreadSummaryCursor>,
    pub event_seq: u64,
}

impl BackendRuntime {
    pub fn list_delegated_subthreads_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        parent_chat_id: &str,
    ) -> Vec<SubthreadView> {
        match host_id {
            HostId::Local => self
                .inner
                .engine
                .list_delegated_subthreads(project_id, parent_chat_id),
            HostId::Remote(_) => decode_subthreads(self.call_host_blocking(
                host_id,
                HostRequest::ListDelegatedSubthreads {
                    project_id: project_id.to_owned(),
                    parent_chat_id: parent_chat_id.to_owned(),
                },
            )),
        }
    }

    pub async fn list_delegated_subthreads_on_host(
        &self,
        host_id: HostId,
        project_id: &str,
        parent_chat_id: &str,
    ) -> Vec<SubthreadView> {
        match host_id {
            HostId::Local => self
                .inner
                .engine
                .list_delegated_subthreads(project_id, parent_chat_id),
            HostId::Remote(_) => decode_subthreads(
                self.call_host(
                    host_id,
                    HostRequest::ListDelegatedSubthreads {
                        project_id: project_id.to_owned(),
                        parent_chat_id: parent_chat_id.to_owned(),
                    },
                )
                .await,
            ),
        }
    }

    pub(crate) fn summarize_thread_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        thread_id: &str,
    ) -> Result<Option<ThreadSummaryInputs>, String> {
        if host_id.is_local() {
            let project = SageProjectId::parse(project_id).map_err(|e| e.to_string())?;
            let thread = SageChatId::parse(thread_id).map_err(|e| e.to_string())?;
            let chats = self
                .inner
                .engine
                .acp()
                .load_thread(&project, &thread)
                .map_err(|e| e.to_string())?;
            if chats.is_empty() {
                return Ok(None);
            }
            let parents: HashSet<&str> = chats
                .iter()
                .filter(|c| c.member.subagent)
                .filter_map(|c| c.member.parent_chat_id.as_deref())
                .collect();
            let mut delegated_subagents = Vec::new();
            for parent in parents {
                let subs = self
                    .inner
                    .engine
                    .load_delegated_subthreads(project_id, parent)
                    .map_err(|e| e.to_string())?;
                delegated_subagents.extend(subs);
            }
            delegated_subagents.sort_by(|a, b| {
                (a.created_at, &a.subthread_id).cmp(&(b.created_at, &b.subthread_id))
            });
            return Ok(Some(ThreadSummaryInputs {
                source: ThreadSummarySource::Local(chats),
                delegated_subagents,
            }));
        }
        let page = self
            .load_chat_page_with_cursor_for_host(host_id, project_id, thread_id, None)
            .map_err(read_error)?;
        let delegated_subagents =
            self.list_delegated_subthreads_for_host(host_id, project_id, thread_id);
        Ok(Some(ThreadSummaryInputs {
            source: ThreadSummarySource::Remote(Box::new(page)),
            delegated_subagents,
        }))
    }

    /// Async thread summary loader overlapping remote page + subthreads in 1 RTT (`#1397`).
    pub(crate) async fn summarize_thread_on_host(
        &self,
        host_id: HostId,
        project_id: &str,
        thread_id: &str,
    ) -> Result<Option<ThreadSummaryInputs>, String> {
        if host_id.is_local() {
            let rt = self.clone();
            let (pid, tid) = (project_id.to_owned(), thread_id.to_owned());
            return self
                .tokio_handle()
                .spawn_blocking(move || rt.summarize_thread_for_host(HostId::Local, &pid, &tid))
                .await
                .map_err(|e| e.to_string())?;
        }
        let (page_res, delegated_subagents) = tokio::join!(
            self.load_chat_page_with_cursor_on_host(host_id, project_id, thread_id, None),
            self.list_delegated_subthreads_on_host(host_id, project_id, thread_id),
        );
        let page = page_res.map_err(read_error)?;
        Ok(Some(ThreadSummaryInputs {
            source: ThreadSummarySource::Remote(Box::new(page)),
            delegated_subagents,
        }))
    }

    pub fn list_threads_for_host(
        &self,
        host_id: HostId,
        ids: Option<&[String]>,
    ) -> sage_core::error::AppResult<Vec<ListedThread>> {
        match host_id {
            HostId::Local => list_threads(self.inner.engine.database(), ids)
                .map_err(|e| sage_core::error::AppError::InvalidRequest(e.to_string())),
            HostId::Remote(_) => {
                let snap = self.bootstrap_for_host(host_id)?;
                let (mut threads, _) = split_side_threads(listed_threads_from_bootstrap(&snap));
                threads.retain(|thread| ids.is_none_or(|ids| ids.contains(&thread.thread_id)));
                Ok(threads)
            }
        }
    }

    pub(crate) fn load_thread_members_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        thread_ids: &[&str],
    ) -> Result<Vec<ThreadMember>, String> {
        match host_id {
            HostId::Local => {
                let project = SageProjectId::parse(project_id).map_err(|e| e.to_string())?;
                load_thread_members(self.inner.engine.database(), &project, thread_ids)
                    .map_err(|e| e.to_string())
            }
            HostId::Remote(_) => {
                let req = HostRequest::LoadThreadMembers {
                    project_id: project_id.to_owned(),
                    thread_ids: thread_ids.iter().map(|s| (*s).to_owned()).collect(),
                };
                decode_thread_members(self.call_host_blocking(host_id, req))
            }
        }
    }

    pub(crate) async fn load_thread_members_on_host(
        &self,
        host_id: HostId,
        project_id: &str,
        thread_ids: Vec<String>,
    ) -> Result<Vec<ThreadMember>, String> {
        match host_id {
            HostId::Local => {
                let refs: Vec<&str> = thread_ids.iter().map(String::as_str).collect();
                self.load_thread_members_for_host(host_id, project_id, &refs)
            }
            HostId::Remote(_) => decode_thread_members(
                self.call_host(
                    host_id,
                    HostRequest::LoadThreadMembers {
                        project_id: project_id.to_owned(),
                        thread_ids,
                    },
                )
                .await,
            ),
        }
    }

    pub(crate) fn first_user_prompt(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> Result<Option<String>, String> {
        let prompts = self.first_and_latest_prompts(host_id, project_id, chat_id);
        Ok(prompts.map_err(read_error)?.0)
    }

    pub(crate) fn build_carried_summary_inputs(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> Result<CarriedSummaryInputs, String> {
        let (first_prompt, latest_prompts) = self
            .first_and_latest_prompts(host_id, project_id, chat_id)
            .map_err(read_error)?;
        if host_id.is_local() {
            let project = SageProjectId::parse(project_id).map_err(|e| e.to_string())?;
            let chat = SageChatId::parse(chat_id).map_err(|e| e.to_string())?;
            let chats = self
                .inner
                .engine
                .acp()
                .load_thread(&project, &chat)
                .map_err(|e| e.to_string())?;
            return Ok(CarriedSummaryInputs {
                first_prompt,
                latest_prompts,
                source: ThreadSummarySource::Local(chats),
            });
        }
        let page = self
            .load_chat_page_with_cursor_for_host(host_id, project_id, chat_id, None)
            .map_err(read_error)?;
        Ok(CarriedSummaryInputs {
            first_prompt,
            latest_prompts,
            source: ThreadSummarySource::Remote(Box::new(page)),
        })
    }

    pub fn saved_chat_selection_meta(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> ChatSelectionMeta {
        if host_id.is_remote() {
            return ChatSelectionMeta::default();
        }
        let db = self.inner.engine.database();
        let session = sage_acp_store::current_or_last_session(db, project_id, chat_id);
        let restored_config = session
            .as_ref()
            .ok()
            .and_then(|s| s.as_ref())
            .and_then(|s| {
                sage_acp_protocol::contract::SageAgentSessionId::parse(&s.session_id).ok()
            })
            .and_then(|sid| {
                sage_acp_store::restored_session_config(db, &sid)
                    .ok()
                    .flatten()
            });
        ChatSelectionMeta {
            session,
            restored_config,
        }
    }

    pub fn chat_tab_exists(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> Option<bool> {
        match host_id {
            HostId::Local => Some(
                chat_tab_exists(self.inner.engine.database(), project_id, chat_id).unwrap_or(false),
            ),
            HostId::Remote(_) => None,
        }
    }

    pub fn mark_chat_read(&self, mark: &ChatReadMark) {
        let (database, settings) = (self.inner.engine.database(), self.settings());
        let _ = sage_workbench_store::mark_read(database, settings, mark);
    }

    pub fn filter_existing_unsent_chats(
        &self,
        host_id: HostId,
        rows: &[UnsentWorkRow],
        local_prefixes: &[&str],
    ) -> (HashSet<String>, HashSet<(String, String)>) {
        if host_id.is_remote() {
            return (HashSet::new(), HashSet::new());
        }
        let db = self.inner.engine.database();
        let chats: HashSet<String> = rows.iter().map(|r| r.chat_id.clone()).collect();
        let kept: HashSet<String> = chats
            .into_iter()
            .filter(|chat| {
                local_prefixes.iter().any(|p| chat.starts_with(p))
                    || sage_acp_store::chat_exists(db, chat).unwrap_or(true)
            })
            .collect();
        let mut sent = HashSet::new();
        for row in rows.iter().filter(|r| r.part == "sending") {
            if let Some(body) = row.body.as_deref()
                && let Some((since, parts)) = parse_sending_mark(body)
                && turn_started_since(db, &row.chat_id, since).unwrap_or(true)
            {
                for part in parts {
                    sent.insert((row.chat_id.clone(), part));
                }
            }
        }
        (kept, sent)
    }
}
