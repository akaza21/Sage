//! `HostId`-scoped thread listing, summaries, subagents, selection metadata, and read marks.

use std::collections::HashSet;

use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_protocol::session_config::SessionConfig;
use sage_acp_service::SubthreadView;
use sage_acp_store::{
    AcpChatPage, ChatSession, ListedThread, ThreadChat, ThreadMember, list_threads,
    load_first_and_latest_prompts, load_thread_members, turn_started_since,
};
use sage_core::error::AppResult;
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{HostRequest, HostResponse};
use sage_workbench_store::{ChatReadMark, SideChatStore, UnsentWorkRow, chat_tab_exists};

use super::BackendRuntime;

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

#[derive(Default)]
pub struct ChatSelectionMeta {
    pub session: Option<ChatSession>,
    pub restored_config: Option<SessionConfig>,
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

    pub fn summarize_thread_for_host(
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
            .map_err(|e| e.to_string())?;
        let delegated_subagents =
            self.list_delegated_subthreads_for_host(host_id, project_id, thread_id);
        Ok(Some(ThreadSummaryInputs {
            source: ThreadSummarySource::Remote(Box::new(page)),
            delegated_subagents,
        }))
    }

    pub fn list_threads_for_host(
        &self,
        host_id: HostId,
        ids: Option<&[String]>,
    ) -> Result<Vec<ListedThread>, String> {
        match host_id {
            HostId::Local => {
                list_threads(self.inner.engine.database(), ids).map_err(|e| e.to_string())
            }
            HostId::Remote(_) => {
                let snap = self
                    .bootstrap_for_host(host_id)
                    .map_err(|e| e.to_string())?;
                Ok(listed_threads_from_bootstrap(&snap, ids))
            }
        }
    }

    pub fn load_thread_members_for_host(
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
            HostId::Remote(_) => Ok(Vec::new()),
        }
    }

    pub fn first_user_prompt(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> Result<Option<String>, String> {
        if host_id.is_local() {
            let project = SageProjectId::parse(project_id).map_err(|e| e.to_string())?;
            let chat = SageChatId::parse(chat_id).map_err(|e| e.to_string())?;
            let (first, _) =
                load_first_and_latest_prompts(self.inner.engine.database(), &project, &chat)
                    .map_err(|e| e.to_string())?;
            return Ok(first);
        }
        let page = self
            .load_chat_page_with_cursor_for_host(host_id, project_id, chat_id, None)
            .map_err(|e| e.to_string())?;
        Ok(page
            .turns
            .as_slice()
            .iter()
            .rev()
            .flat_map(|t| t.items.as_slice())
            .find_map(|item| match &item.content {
                sage_acp_store::ItemContent::UserPrompt { text } => Some(text.as_str().to_owned()),
                _ => None,
            }))
    }

    pub fn build_carried_summary_inputs(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> Result<CarriedSummaryInputs, String> {
        if host_id.is_local() {
            let project = SageProjectId::parse(project_id).map_err(|e| e.to_string())?;
            let chat = SageChatId::parse(chat_id).map_err(|e| e.to_string())?;
            let db = self.inner.engine.database();
            let chats = self
                .inner
                .engine
                .acp()
                .load_thread(&project, &chat)
                .map_err(|e| e.to_string())?;
            let (first_prompt, latest_prompts) =
                load_first_and_latest_prompts(db, &project, &chat).map_err(|e| e.to_string())?;
            return Ok(CarriedSummaryInputs {
                first_prompt,
                latest_prompts,
                source: ThreadSummarySource::Local(chats),
            });
        }
        let page = self
            .load_chat_page_with_cursor_for_host(host_id, project_id, chat_id, None)
            .map_err(|e| e.to_string())?;
        let mut user_prompts = page
            .turns
            .as_slice()
            .iter()
            .flat_map(|t| t.items.as_slice())
            .filter_map(|item| match &item.content {
                sage_acp_store::ItemContent::UserPrompt { text } => Some(text.as_str().to_owned()),
                _ => None,
            });
        let latest_prompt = user_prompts.next();
        let first_prompt = user_prompts.next_back().or_else(|| latest_prompt.clone());
        Ok(CarriedSummaryInputs {
            first_prompt,
            latest_prompts: latest_prompt.into_iter().collect(),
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
        let session = sage_acp_store::current_or_last_session(db, project_id, chat_id)
            .ok()
            .flatten();
        let restored_config = session
            .as_ref()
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

    pub fn main_chat_of(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<Option<String>> {
        match host_id {
            HostId::Local => self
                .inner
                .engine
                .database()
                .main_chat_of(project_id, chat_id),
            HostId::Remote(_) => Ok(None),
        }
    }

    pub fn chat_tab_exists(&self, host_id: HostId, project_id: &str, chat_id: &str) -> bool {
        match host_id {
            HostId::Local => {
                chat_tab_exists(self.inner.engine.database(), project_id, chat_id).unwrap_or(false)
            }
            HostId::Remote(_) => false,
        }
    }

    pub fn mark_chat_read(&self, host_id: HostId, mark: &ChatReadMark) {
        if host_id.is_local() {
            let _ = sage_workbench_store::mark_read(
                self.inner.engine.database(),
                self.settings(),
                mark,
            );
        }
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

pub fn listed_threads_from_bootstrap(
    snap: &sage_domain::project::BootstrapSnapshot,
    ids: Option<&[String]>,
) -> Vec<ListedThread> {
    let mut out = Vec::new();
    for container in snap.projects.iter().chain(&snap.unscoped_chats) {
        let project_name = (!container.name.trim().is_empty()).then(|| container.name.clone());
        for chat in &container.rail_chats {
            if let Some(filter) = ids
                && !filter.iter().any(|id| id == &chat.id)
            {
                continue;
            }
            let updated = chat.updated_at.or(chat.finished_at).unwrap_or(0);
            out.push(ListedThread {
                project_id: container.id.clone(),
                project_name: project_name.clone(),
                thread_id: chat.id.clone(),
                title: chat.title.clone(),
                updated_at: updated,
                pinned: chat.pinned,
                binding_id: chat.last_binding_id.clone(),
                created_at: updated,
            });
        }
    }
    out
}

fn decode_subthreads(resp: AppResult<HostResponse>) -> Vec<SubthreadView> {
    match resp {
        Ok(HostResponse::Subthreads { items_json }) => items_json
            .into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect(),
        _ => Vec::new(),
    }
}

fn parse_sending_mark(body: &str) -> Option<(i64, Vec<String>)> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let since = v["since"].as_i64()?;
    let parts = v["parts"]
        .as_array()?
        .iter()
        .filter_map(|p| p.as_str().map(str::to_owned))
        .collect();
    Some((since, parts))
}
