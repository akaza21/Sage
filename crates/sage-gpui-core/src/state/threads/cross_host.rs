use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use sage_acp_store::ListedThread;
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_ui_model::{ChatRailStatusViewModel, RailSessionStatus};
use sage_workbench_store::{CrossHostSideThread, MAX_CROSS_HOST_SIDE_THREADS};

use super::row::{ChatWork, SideChat, ThreadRow};
use sage_domain::chat::display_chat_title;

#[derive(Default)]
pub(super) struct CrossHostLinkIndex {
    child_to_parent: HashMap<String, String>,
    parents: HashSet<String>,
}

impl CrossHostLinkIndex {
    pub(super) fn rebuild(&mut self, links: &[CrossHostSideThread]) {
        self.child_to_parent.clear();
        self.parents.clear();
        for link in links {
            if parse_host_id(&link.child_host_id).is_none()
                || parse_host_id(&link.parent_host_id).is_none()
            {
                continue;
            }
            self.child_to_parent
                .insert(link.chat_id.clone(), link.parent_thread_id.clone());
            self.parents.insert(link.parent_thread_id.clone());
        }
    }

    pub(super) fn has_link(&self, chat_id: &str) -> bool {
        self.child_to_parent.contains_key(chat_id) || self.parents.contains(chat_id)
    }

    pub(super) fn child_parent_ids(&self) -> HashMap<String, String> {
        self.child_to_parent.clone()
    }
}

pub(super) fn upsert_cross_host_link_and_row(
    raw_rows: &mut Vec<Arc<ThreadRow>>,
    links: &mut Vec<CrossHostSideThread>,
    link: CrossHostSideThread,
    project_id: String,
    project_name: Option<String>,
    host_id: HostId,
) {
    let chat_id = link.chat_id.clone();
    let created_at = link.created_at_ms;
    links.retain(|l| l.chat_id != chat_id);
    links.push(link);
    if links.len() > MAX_CROSS_HOST_SIDE_THREADS {
        links.sort_by(|a, b| (a.created_at_ms, &a.chat_id).cmp(&(b.created_at_ms, &b.chat_id)));
        let drop = links.len() - MAX_CROSS_HOST_SIDE_THREADS;
        links.drain(..drop);
    }
    if !raw_rows
        .iter()
        .any(|row| row.host_id == host_id && row.thread.thread_id == chat_id)
    {
        let listed = ListedThread {
            project_id,
            project_name,
            thread_id: chat_id,
            title: String::new(),
            updated_at: created_at,
            pinned: false,
            binding_id: None,
            created_at,
            parent_chat_id: None,
        };
        raw_rows.push(Arc::new(ThreadRow::unloaded_for_host(host_id, listed)));
    }
}

pub(crate) fn host_id_to_key(host_id: HostId) -> String {
    match host_id {
        HostId::Local => "local".to_owned(),
        HostId::Remote(iid) => iid.to_string(),
    }
}

pub(crate) fn parse_host_id(raw: &str) -> Option<HostId> {
    if raw == "local" {
        Some(HostId::Local)
    } else {
        HostInstanceId::parse(raw).ok().map(HostId::Remote)
    }
}

pub(super) fn fold_cross_host_rows(
    raw_rows: &[Arc<ThreadRow>],
    links: &[CrossHostSideThread],
    drafts: &HashSet<String>,
) -> Vec<Arc<ThreadRow>> {
    if links.is_empty() {
        return raw_rows.to_vec();
    }
    let present: HashSet<(HostId, &str)> = raw_rows
        .iter()
        .map(|row| (row.host_id, row.thread.thread_id.as_str()))
        .collect();

    let mut parent_keys: HashSet<(HostId, &str)> = HashSet::new();
    let mut active_links: Vec<(HostId, &str, HostId, &str)> = Vec::new();
    let mut orphaned_children: HashSet<(HostId, &str)> = HashSet::new();
    for link in links {
        let (Some(child_host), Some(parent_host)) = (
            parse_host_id(&link.child_host_id),
            parse_host_id(&link.parent_host_id),
        ) else {
            continue;
        };
        if link.chat_id == link.parent_thread_id {
            continue;
        }
        let child_key = (child_host, link.chat_id.as_str());
        let parent_key = (parent_host, link.parent_thread_id.as_str());
        if present.contains(&child_key) {
            if present.contains(&parent_key) {
                parent_keys.insert(parent_key);
                active_links.push((
                    child_host,
                    link.chat_id.as_str(),
                    parent_host,
                    link.parent_thread_id.as_str(),
                ));
            } else {
                orphaned_children.insert(child_key);
            }
        }
    }
    if active_links.is_empty() && orphaned_children.is_empty() {
        return raw_rows.to_vec();
    }

    let mut child_to_parent: HashMap<(HostId, &str), (HostId, &str)> = HashMap::new();
    for (child_host, child_id, parent_host, parent_id) in active_links {
        let child_key = (child_host, child_id);
        if parent_keys.contains(&child_key) {
            continue;
        }
        child_to_parent.insert(child_key, (parent_host, parent_id));
    }

    let mut attached: HashMap<(HostId, String), Vec<&Arc<ThreadRow>>> = HashMap::new();
    let mut kept: Vec<Arc<ThreadRow>> = Vec::with_capacity(raw_rows.len());
    for row in raw_rows {
        let key = (row.host_id, row.thread.thread_id.as_str());
        if let Some(&(parent_host, parent_id)) = child_to_parent.get(&key) {
            attached
                .entry((parent_host, parent_id.to_owned()))
                .or_default()
                .push(row);
        } else if orphaned_children.contains(&key)
            && row.rail.is_none()
            && row.side_chats.is_empty()
            && row.thread.binding_id.is_none()
            && display_chat_title(&row.thread.title) == "New chat"
            && !drafts.contains(&row.thread.thread_id)
        {
            continue;
        } else {
            kept.push(Arc::clone(row));
        }
    }

    for row in &mut kept {
        let key = (row.host_id, row.thread.thread_id.clone());
        let Some(children) = attached.remove(&key) else {
            continue;
        };
        let mut children = children;
        children.sort_by_key(|c| (c.thread.created_at, c.thread.thread_id.as_str()));
        let parent = Arc::make_mut(row);
        for child in children {
            let child_id = child.thread.thread_id.clone();
            if parent.side_chats.iter().any(|s| s.chat_id == child_id) {
                continue;
            }
            for cid in &child.chat_ids {
                if !parent.chat_ids.contains(cid) {
                    parent.chat_ids.push(cid.clone());
                }
            }
            parent.unread |= child.unread;
            parent.settled_at = parent.settled_at.max(child.settled_at);
            parent.rail = merge_rail(parent.rail, child.rail);
            let work = if child.main_chat.chat_ids.is_empty() {
                ChatWork {
                    chat_ids: child.chat_ids.clone(),
                    rail: child.rail,
                    unread: child.unread,
                }
            } else {
                child.main_chat.clone()
            };
            parent.side_chats.push(SideChat {
                chat_id: child_id,
                project_id: child.thread.project_id.clone(),
                host_id: child.host_id,
                offline_cached: child.offline_cached,
                title: child.thread.title.clone(),
                updated_at: child.settled_at.max(child.thread.updated_at),
                work,
            });
            for nested in &child.side_chats {
                if !parent
                    .side_chats
                    .iter()
                    .any(|s| s.chat_id == nested.chat_id)
                {
                    parent.side_chats.push(nested.clone());
                }
            }
        }
    }
    kept
}

fn merge_rail(
    parent: Option<ChatRailStatusViewModel>,
    child: Option<ChatRailStatusViewModel>,
) -> Option<ChatRailStatusViewModel> {
    match (parent, child) {
        (None, other) | (other, None) => other,
        (Some(p), Some(c)) => {
            let attention = p.attention.or(c.attention);
            let base = if p.status == RailSessionStatus::Working
                || c.status == RailSessionStatus::Working
            {
                ChatRailStatusViewModel::new(RailSessionStatus::Working, None)
            } else {
                p
            };
            Some(base.with_open_request(attention))
        }
    }
}
