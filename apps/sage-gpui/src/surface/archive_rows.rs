//! Archived-row projection helper for `surface/archive.rs` (`#1426`).

use std::cmp::Reverse;

use gpui::SharedString;
use sage_host_protocol::id::HostId;
use sage_workbench_store::ArchivedThreadSummaryItem;

use super::super::host_filter::HostFilter;
use crate::agent::{archived_place, confirm_delete_label};
use crate::shell::display_chat_title;
use crate::state::WorkbenchState;

pub(super) struct ArchivedChat {
    pub(super) host_id: HostId,
    pub(super) project_id: String,
    pub(super) place: SharedString,
    pub(super) delete_label: SharedString,
    pub(super) id: String,
    pub(super) title: SharedString,
    pub(super) updated_at: Option<i64>,
}

pub(super) fn build_archived_rows(
    state: &WorkbenchState,
    host_filter: HostFilter,
    local_items: &[ArchivedThreadSummaryItem],
    query: &str,
) -> Vec<ArchivedChat> {
    let mut chats = Vec::with_capacity(local_items.len());
    let has_computers = !state.hosts.records.is_empty();
    if host_filter.shows(HostId::Local) {
        let on_computer = if has_computers {
            format!(" · {}", state.host_display_name(&HostId::Local))
        } else {
            String::new()
        };
        for item in local_items {
            let name = item
                .project_name
                .as_deref()
                .filter(|n| !n.is_empty())
                .unwrap_or("No project");
            let title = display_chat_title(&item.summary.title);
            chats.push(ArchivedChat {
                host_id: HostId::Local,
                project_id: item.project_id.clone(),
                place: format!(
                    "{}{on_computer}",
                    archived_place(name, item.summary.other_chats)
                )
                .into(),
                delete_label: confirm_delete_label(item.summary.other_chats).into(),
                id: item.summary.id.clone(),
                title: title.into(),
                updated_at: item.summary.updated_at,
            });
        }
    }
    let remote_hosts = state
        .all_known_hosts()
        .into_iter()
        .filter(|host_id| host_id.is_remote() && host_filter.shows(*host_id));
    for host_id in remote_hosts {
        let on_computer = if has_computers {
            format!(" · {}", state.host_display_name(&host_id))
        } else {
            String::new()
        };
        for project in state.chat_containers_on(host_id) {
            let name = if project.name.is_empty() {
                "No project"
            } else {
                &project.name
            };
            let in_project = name.to_lowercase().contains(query);
            for chat in &project.rail_archived {
                let title = display_chat_title(&chat.title);
                if in_project || title.to_lowercase().contains(query) {
                    chats.push(ArchivedChat {
                        host_id,
                        project_id: project.id.clone(),
                        place: format!("{}{on_computer}", archived_place(name, chat.other_chats))
                            .into(),
                        delete_label: confirm_delete_label(chat.other_chats).into(),
                        id: chat.id.clone(),
                        title: title.into(),
                        updated_at: chat.updated_at,
                    });
                }
            }
        }
    }
    chats.sort_by_key(|chat| Reverse(chat.updated_at));
    chats
}
