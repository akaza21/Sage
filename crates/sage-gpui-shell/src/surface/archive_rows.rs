//! Archived-row projection helper for `surface/archive.rs` (`#1426`).

use std::cmp::Reverse;
use std::collections::HashMap;

use gpui::SharedString;
use sage_acp_store::ThreadSummaryCursor;
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_workbench_store::ArchivedThreadSummaryItem;

use super::super::host_filter::HostFilter;
use sage_domain::chat::display_chat_title;
use sage_gpui_chat::agent::{archived_place, confirm_delete_label};
use sage_gpui_core::state::WorkbenchState;

#[derive(Default)]
pub(super) struct RemoteArchivedHostPage {
    pub(super) items: Vec<ArchivedThreadSummaryItem>,
    pub(super) next_cursor: Option<ThreadSummaryCursor>,
    pub(super) total_roots: u64,
    pub(super) paged: bool,
}

pub(super) struct ArchivedChat {
    pub(super) host_id: HostId,
    pub(super) project_id: String,
    pub(super) place: SharedString,
    pub(super) delete_label: SharedString,
    pub(super) id: String,
    pub(super) title: SharedString,
    pub(super) updated_at: Option<i64>,
}

fn push_paged_items(
    out: &mut Vec<ArchivedChat>,
    host_id: HostId,
    on_computer: &str,
    items: &[ArchivedThreadSummaryItem],
) {
    for item in items {
        let name = item
            .project_name
            .as_deref()
            .filter(|n| !n.is_empty())
            .unwrap_or("No project");
        let title = display_chat_title(&item.summary.title);
        out.push(ArchivedChat {
            host_id,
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

pub(super) fn build_archived_rows(
    state: &WorkbenchState,
    host_filter: HostFilter,
    local_items: &[ArchivedThreadSummaryItem],
    remote_pages: &HashMap<HostInstanceId, RemoteArchivedHostPage>,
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
        push_paged_items(&mut chats, HostId::Local, &on_computer, local_items);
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
        if let HostId::Remote(iid) = host_id
            && let Some(page) = remote_pages.get(&iid)
            && page.paged
        {
            push_paged_items(&mut chats, host_id, &on_computer, &page.items);
            continue;
        }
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

pub(super) fn matching_local_project_ids(state: &WorkbenchState, query: &str) -> Vec<String> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    state
        .chat_containers_on(HostId::Local)
        .filter(|project| {
            let name = if project.name.is_empty() {
                "No project"
            } else {
                &project.name
            };
            name.to_lowercase().contains(&needle)
        })
        .map(|project| project.id.clone())
        .collect()
}

pub(super) fn append_unique_archived(
    target: &mut Vec<ArchivedThreadSummaryItem>,
    incoming: Vec<ArchivedThreadSummaryItem>,
    append: bool,
) {
    if !append {
        *target = incoming;
        return;
    }
    let existing: std::collections::HashSet<String> =
        target.iter().map(|item| item.summary.id.clone()).collect();
    for item in incoming {
        if !existing.contains(&item.summary.id) {
            target.push(item);
        }
    }
}

pub(super) struct ArchivedFetchPlan {
    pub(super) runtime: sage_gpui_core::runtime::BackendRuntime,
    pub(super) fetch_local: bool,
    pub(super) local_projects: Vec<String>,
    pub(super) local_cursor: Option<ThreadSummaryCursor>,
    pub(super) remote_targets: Vec<(HostInstanceId, Option<ThreadSummaryCursor>)>,
    pub(super) query: Option<String>,
    pub(super) page_size: usize,
}

pub(super) type ArchivedPageOutcome =
    Result<sage_workbench_store::ArchivedThreadSummaryPage, String>;

pub(super) type ArchivedFetchResult = (
    Option<ArchivedPageOutcome>,
    Vec<(HostInstanceId, ArchivedPageOutcome)>,
);

pub(super) fn run_archived_fetch(plan: ArchivedFetchPlan) -> ArchivedFetchResult {
    let local = plan.fetch_local.then(|| {
        plan.runtime
            .page_local_archived_threads_matching(
                &plan.local_projects,
                plan.query.as_deref(),
                plan.local_cursor,
                plan.page_size,
            )
            .map_err(|e| e.public_message())
    });
    let mut remotes = Vec::with_capacity(plan.remote_targets.len());
    for (iid, cursor) in plan.remote_targets {
        let page = plan
            .runtime
            .page_archived_threads_for_host(
                HostId::Remote(iid),
                None,
                plan.query.as_deref(),
                cursor,
                plan.page_size,
            )
            .map_err(|e| e.public_message());
        remotes.push((iid, page));
    }
    (local, remotes)
}

pub(super) fn collect_remote_fetch_targets(
    state: &WorkbenchState,
    host_filter: HostFilter,
    remote_pages: &HashMap<HostInstanceId, RemoteArchivedHostPage>,
    append: bool,
) -> Vec<(HostInstanceId, Option<ThreadSummaryCursor>)> {
    state
        .all_known_hosts()
        .into_iter()
        .filter_map(|host_id| {
            let HostId::Remote(iid) = host_id else {
                return None;
            };
            if !host_filter.shows(host_id) || !state.is_host_connected(&host_id) {
                return None;
            }
            if append {
                let cursor = remote_pages.get(&iid)?.next_cursor.clone()?;
                Some((iid, Some(cursor)))
            } else {
                Some((iid, None))
            }
        })
        .collect()
}
