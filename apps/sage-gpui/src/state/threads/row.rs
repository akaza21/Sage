use std::cmp::Ordering;
use std::collections::HashSet;

use sage_acp_store::{ListedThread, ThreadMember};
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_ui_model::{
    ChatRailStatusViewModel, RailAttention, RailSessionStatus, SubagentUiState,
    project_chat_rail_status,
};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThreadKey {
    pub host_id: HostId,
    pub thread_id: String,
}

impl ThreadKey {
    pub fn new(host_id: HostId, thread_id: impl Into<String>) -> Self {
        Self {
            host_id,
            thread_id: thread_id.into(),
        }
    }

    pub fn row_key(&self) -> String {
        match self.host_id {
            HostId::Local => format!("local:{}", self.thread_id),
            HostId::Remote(iid) => format!("{iid}:{}", self.thread_id),
        }
    }
}

pub(crate) fn host_sort_key(host_id: HostId) -> (u8, Option<HostInstanceId>) {
    match host_id {
        HostId::Local => (0, None),
        HostId::Remote(iid) => (1, Some(iid)),
    }
}

impl Ord for ThreadKey {
    fn cmp(&self, other: &Self) -> Ordering {
        (host_sort_key(self.host_id), self.thread_id.as_str())
            .cmp(&(host_sort_key(other.host_id), other.thread_id.as_str()))
    }
}

impl PartialOrd for ThreadKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

pub(crate) fn thread_row_sort_cmp(a: &ThreadRow, b: &ThreadRow) -> Ordering {
    (
        b.settled_at,
        b.thread.thread_id.as_str(),
        host_sort_key(a.host_id),
    )
        .cmp(&(
            a.settled_at,
            a.thread.thread_id.as_str(),
            host_sort_key(b.host_id),
        ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadRow {
    pub host_id: HostId,
    pub thread: ListedThread,
    pub chat_ids: Vec<String>,
    pub side_chats: Vec<SideChat>,
    pub rail: Option<ChatRailStatusViewModel>,
    pub main_chat: ChatWork,
    pub loaded: bool,
    pub(crate) ever_loaded: bool,
    pub unread: bool,
    pub settled_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideChat {
    pub chat_id: String,
    pub project_id: String,
    pub host_id: HostId,
    pub title: String,
    pub updated_at: i64,
    pub work: ChatWork,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatWork {
    pub chat_ids: Vec<String>,
    pub rail: Option<ChatRailStatusViewModel>,
    pub unread: bool,
}

impl ChatWork {
    fn estimated_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self
                .chat_ids
                .iter()
                .map(|id| std::mem::size_of::<String>() + id.capacity())
                .sum::<usize>()
    }

    fn of_refs(chat_id: &str, members: &[&ThreadMember], unread: &HashSet<String>) -> Self {
        let works_for_chat = |member: &&&ThreadMember| {
            let mut worker: &ThreadMember = member;
            for _ in 0..members.len() {
                if !worker.subagent {
                    break;
                }
                let parent = worker.parent_chat_id.as_deref();
                let mut parents = members.iter().copied();
                match parents.find(|other| Some(other.status.chat_id.as_str()) == parent) {
                    Some(parent) => worker = parent,
                    None => return worker.thread_id == chat_id,
                }
            }
            worker.status.chat_id.as_str() == chat_id
        };
        let working: Vec<&ThreadMember> = members.iter().filter(works_for_chat).copied().collect();
        Self {
            chat_ids: working.iter().copied().map(member_chat_id).collect(),
            rail: thread_rail(working.iter().copied()),
            unread: unread.contains(chat_id),
        }
    }
}

impl SideChat {
    pub fn key(&self) -> ThreadKey {
        ThreadKey::new(self.host_id, self.chat_id.clone())
    }

    pub fn estimated_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.chat_id.capacity()
            + self.project_id.capacity()
            + self.title.capacity()
            + self.work.estimated_bytes()
    }
}

fn member_chat_id(member: &ThreadMember) -> String {
    member.status.chat_id.as_str().to_owned()
}

impl ThreadRow {
    pub fn key(&self) -> ThreadKey {
        ThreadKey::new(self.host_id, self.thread.thread_id.clone())
    }

    pub fn estimated_bytes(&self) -> usize {
        let listed_bytes = self.thread.project_id.capacity()
            + self
                .thread
                .project_name
                .as_ref()
                .map_or(0, String::capacity)
            + self.thread.thread_id.capacity()
            + self.thread.title.capacity()
            + self.thread.binding_id.as_ref().map_or(0, String::capacity)
            + self
                .thread
                .parent_chat_id
                .as_ref()
                .map_or(0, String::capacity);
        let chat_ids_bytes: usize = self
            .chat_ids
            .iter()
            .map(|id| std::mem::size_of::<String>() + id.capacity())
            .sum();
        let side_bytes: usize = self.side_chats.iter().map(SideChat::estimated_bytes).sum();
        std::mem::size_of::<Self>()
            + listed_bytes
            + chat_ids_bytes
            + side_bytes
            + self.main_chat.estimated_bytes()
    }

    pub fn host_id_for_chat(&self, chat_id: &str) -> HostId {
        self.side_chats
            .iter()
            .find(|side| {
                side.chat_id == chat_id || side.work.chat_ids.iter().any(|id| id == chat_id)
            })
            .map_or(self.host_id, |side| side.host_id)
    }

    pub fn project_id_for_chat(&self, chat_id: &str) -> &str {
        self.side_chats
            .iter()
            .find(|side| {
                side.chat_id == chat_id || side.work.chat_ids.iter().any(|id| id == chat_id)
            })
            .map_or(self.thread.project_id.as_str(), |side| {
                side.project_id.as_str()
            })
    }

    pub fn has_host(&self, host_id: HostId) -> bool {
        self.host_id == host_id || self.side_chats.iter().any(|side| side.host_id == host_id)
    }

    pub(crate) fn side_chat_has_run(&self, chat_id: &str) -> bool {
        let mut side_chats = self.side_chats.iter();
        side_chats.any(|side| side.chat_id == chat_id && side.work.rail.is_some())
    }

    pub fn unloaded_for_host(host_id: HostId, thread: ListedThread) -> Self {
        Self {
            host_id,
            settled_at: thread.updated_at,
            chat_ids: vec![thread.thread_id.clone()],
            side_chats: Vec::new(),
            rail: None,
            main_chat: ChatWork::default(),
            loaded: false,
            ever_loaded: false,
            unread: false,
            thread,
        }
    }

    pub(in crate::state) fn add_side_chat(&mut self, chat_id: String, title: String) {
        if let Some(known) = self.side_chats.iter_mut().find(|it| it.chat_id == chat_id) {
            known.title = title;
            return;
        }
        self.chat_ids.push(chat_id.clone());
        self.side_chats.push(SideChat {
            chat_id,
            project_id: self.thread.project_id.clone(),
            host_id: self.host_id,
            title,
            updated_at: self.settled_at,
            work: ChatWork::default(),
        });
    }

    pub(in crate::state) fn relisted(&self, listed: ListedThread) -> Self {
        let settled_at = match self.rail {
            Some(_) => self.settled_at,
            None => listed.updated_at,
        };
        Self {
            loaded: self.loaded && listed.updated_at <= self.thread.updated_at,
            thread: ListedThread {
                updated_at: listed.updated_at.max(self.thread.updated_at),
                ..listed
            },
            settled_at,
            ..self.clone()
        }
    }

    pub(super) fn mark_chat(&mut self, chat_id: &str, unread: bool) -> bool {
        let before = self.unread;
        let main_before = self.main_chat.unread;
        let mut side_changed = false;
        if self.thread.thread_id == chat_id {
            self.main_chat.unread = unread;
        }
        let mut side_chats = self.side_chats.iter_mut();
        if let Some(side) = side_chats.find(|side| side.chat_id == chat_id) {
            side_changed = side.work.unread != unread;
            side.work.unread = unread;
        }
        self.unread = self.main_chat.unread || self.side_chats.iter().any(|side| side.work.unread);
        self.unread != before || self.main_chat.unread != main_before || side_changed
    }

    pub(super) fn with_members(&self, members: &[ThreadMember], unread: &HashSet<String>) -> Self {
        let refs: Vec<&ThreadMember> = members.iter().collect();
        self.with_member_refs(&refs, unread)
    }

    pub(in crate::state) fn with_member_refs(
        &self,
        members: &[&ThreadMember],
        unread: &HashSet<String>,
    ) -> Self {
        let turns = || {
            members
                .iter()
                .filter_map(|member| member.status.latest_turn.as_ref())
        };
        let updated_at = turns().map(|turn| turn.updated_at).max();
        let settled_at = turns()
            .map(|turn| turn.terminal_at.unwrap_or(turn.created_at))
            .max();
        let mut side_chats: Vec<&ThreadMember> = members
            .iter()
            .copied()
            .filter(|member| !member.subagent && member.parent_chat_id.is_some())
            .collect();
        side_chats.sort_by_key(|member| (member.created_at, member.status.chat_id.as_str()));
        Self {
            host_id: self.host_id,
            thread: ListedThread {
                updated_at: updated_at.max(Some(self.thread.updated_at)).unwrap_or(0),
                ..self.thread.clone()
            },
            chat_ids: members.iter().copied().map(member_chat_id).collect(),
            side_chats: side_chats
                .into_iter()
                .map(|member| {
                    let updated_at = member
                        .status
                        .latest_turn
                        .as_ref()
                        .map_or(member.created_at, |t| t.terminal_at.unwrap_or(t.updated_at));
                    SideChat {
                        chat_id: member_chat_id(member),
                        project_id: self.thread.project_id.clone(),
                        host_id: self.host_id,
                        title: member.status.title.as_str().to_owned(),
                        updated_at,
                        work: ChatWork::of_refs(member.status.chat_id.as_str(), members, unread),
                    }
                })
                .collect(),
            rail: thread_rail(members.iter().copied()),
            main_chat: ChatWork::of_refs(&self.thread.thread_id, members, unread),
            loaded: true,
            ever_loaded: true,
            unread: members
                .iter()
                .any(|member| unread.contains(member.status.chat_id.as_str())),
            settled_at: settled_at.unwrap_or(self.settled_at),
        }
    }
}

pub(super) fn thread_rail<'a>(
    members: impl Iterator<Item = &'a ThreadMember> + Clone,
) -> Option<ChatRailStatusViewModel> {
    let latest = members
        .clone()
        .filter(|member| !member.subagent)
        .filter_map(|member| member.status.latest_turn.as_ref())
        .max_by_key(|turn| turn.created_at)?;
    let rails: Vec<_> = members
        .clone()
        .map(|member| project_chat_rail_status(member.status.latest_turn.as_ref()))
        .collect();
    let states = || {
        members.clone().filter_map(|member| {
            let lifecycle = member.lifecycle.as_deref()?;
            Some(SubagentUiState::from_sagerun(
                lifecycle,
                member.wait_reason.as_deref(),
            ))
        })
    };
    let waiting = rails
        .iter()
        .find(|rail| rail.status == RailSessionStatus::Waiting)
        .and_then(|rail| rail.attention)
        .or_else(|| {
            states()
                .any(|state| state == SubagentUiState::WaitingSpawnApproval)
                .then_some(RailAttention::Approval)
        });
    let working = rails
        .iter()
        .any(|rail| rail.status == RailSessionStatus::Working)
        || states().any(SubagentUiState::is_active);
    let rail = if working {
        ChatRailStatusViewModel::new(RailSessionStatus::Working, None)
    } else {
        project_chat_rail_status(Some(latest))
    };
    Some(rail.with_open_request(waiting))
}
