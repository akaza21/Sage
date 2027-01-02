//! Incremental O(delta) table patching, host/project metadata collection, and `ThreadsPage` sync helpers (`#1395`, `#1397`).

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use gpui::{Context, SharedString};
use sage_host_protocol::id::HostId;

use super::super::ThreadsPage;
use super::super::filter::{ProjectFilter, project_label};
use super::super::inputs::Inputs;
use super::{Item, Listing, TableThread, ThreadTable};
use sage_gpui_core::state::{ThreadKey, ThreadRow, WorkbenchState};
use sage_gpui_core::ui::Status;

impl ThreadTable {
    /// Patches only the affected `ThreadKey` rows in place when filter membership, side-chat
    /// structure, and sort order are unchanged (0 rebuilds / 0 sorts for badge/unread updates `#1395`).
    pub(in super::super) fn patch_in_place(
        &mut self,
        state: &WorkbenchState,
        listing: &Listing<'_>,
        expanded: &HashSet<ThreadKey>,
        keys: &[ThreadKey],
    ) -> bool {
        if keys.is_empty() {
            return true;
        }
        let mut updates: Vec<(usize, TableThread)> = Vec::with_capacity(keys.len());
        for key in keys {
            let Some(&idx) = self.thread_pos.get(key) else {
                return false;
            };
            let Some(row) = state.thread_list().row_by_key(key) else {
                return false;
            };
            let prev = &self.threads[idx];
            if prev.row.settled_at != row.settled_at
                || prev.row.thread.created_at != row.thread.created_at
                || (expanded.contains(key) && prev.row.side_chats.len() != row.side_chats.len())
            {
                return false;
            }
            if !row_matches_listing(state, row, listing) {
                return false;
            }
            let next = TableThread::new(state, row);
            if prev.status != next.status || prev.row.side_chats.len() != next.row.side_chats.len()
            {
                return false;
            }
            updates.push((idx, next));
        }
        for (idx, next) in updates {
            self.threads[idx] = next;
        }
        true
    }

    pub(in super::super) fn row_key_for(&self, host_id: HostId, id: &str) -> String {
        if self.duplicate_ids.contains(id) && host_id.is_remote() {
            ThreadKey::new(host_id, id).row_key()
        } else {
            id.to_owned()
        }
    }

    pub(super) fn key_of_index(&self, index: usize) -> &str {
        self.row_keys.get(index).map_or("", String::as_str)
    }

    pub(in super::super) fn thread_index_of(&self, key: &ThreadKey) -> Option<usize> {
        self.thread_pos.get(key).copied()
    }
}

impl ThreadsPage {
    pub(in super::super) fn ensure_expanded_details(
        &self,
        expanded_rows: &[Arc<ThreadRow>],
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |state, cx| {
            state.ensure_thread_list(cx);
            if expanded_rows.is_empty() {
                return;
            }
            let mut wanted = Vec::new();
            for row in expanded_rows {
                wanted.push((
                    row.host_id,
                    row.thread.project_id.as_str(),
                    row.thread.thread_id.as_str(),
                ));
                for side in &row.side_chats {
                    if side.host_id != row.host_id {
                        wanted.push((
                            side.host_id,
                            side.project_id.as_str(),
                            side.chat_id.as_str(),
                        ));
                    }
                }
            }
            state.ensure_threads_on_host(wanted, cx);
        });
    }

    pub(in super::super) fn try_patch_in_place(
        &mut self,
        keys: &[ThreadKey],
        cx: &mut Context<Self>,
    ) -> bool {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let listing = Listing {
            filter: self.filter,
            project: &self.project,
            host: self.host.shown,
            group_by_host: self.list_group_by_host,
            has_pull_request: self.has_pull_request,
            query: &query,
            order: self.order,
        };
        let state = self.state.read(cx);
        if self
            .table
            .patch_in_place(state, &listing, &self.expanded, keys)
        {
            self.drawn_from = Some(Inputs::capture(state));
            cx.notify();
            return true;
        }
        false
    }
}

pub(super) fn collect_hosts(
    state: &WorkbenchState,
    rows: &[Arc<ThreadRow>],
) -> Vec<(HostId, SharedString, bool)> {
    let mut host_ids = vec![HostId::Local];
    for h in state.all_known_hosts() {
        if !host_ids.contains(&h) {
            host_ids.push(h);
        }
    }
    for row in rows {
        if !host_ids.contains(&row.host_id) {
            host_ids.push(row.host_id);
        }
        for side in &row.side_chats {
            if !host_ids.contains(&side.host_id) {
                host_ids.push(side.host_id);
            }
        }
    }
    host_ids
        .into_iter()
        .map(|h| {
            (
                h,
                SharedString::from(state.host_display_name(&h)),
                state.is_host_connected(&h),
            )
        })
        .collect()
}

pub(super) fn collect_projects(
    state: &WorkbenchState,
    rows: &[Arc<ThreadRow>],
) -> Vec<(ProjectFilter, SharedString)> {
    let named: BTreeMap<_, _> = rows
        .iter()
        .map(|row| {
            let thread = &row.thread;
            let id = thread.project_name.is_some().then_some(&thread.project_id);
            ((project_label(thread), id), row.host_id)
        })
        .collect();
    named
        .iter()
        .map(|(&(name, id), host)| {
            let Some(id) = id else {
                return (ProjectFilter::NoProject, name.to_owned().into());
            };
            let is_elsewhere = named.iter().any(|(&(other, other_id), other_host)| {
                other == name && other_id.is_some() && other_host != host
            });
            let label = if is_elsewhere {
                format!("{name} · {}", state.host_display_name(host))
            } else {
                name.to_owned()
            };
            (ProjectFilter::Project(id.clone()), label.into())
        })
        .collect()
}

pub(super) fn collect_duplicate_ids(rows: &[Arc<ThreadRow>]) -> HashSet<String> {
    let mut seen: HashSet<&str> = HashSet::with_capacity(rows.len());
    let mut dupes = HashSet::new();
    for row in rows {
        if !seen.insert(row.thread.thread_id.as_str()) {
            dupes.insert(row.thread.thread_id.clone());
        }
        for side in &row.side_chats {
            if !seen.insert(side.chat_id.as_str()) {
                dupes.insert(side.chat_id.clone());
            }
        }
    }
    dupes
}

pub(super) fn push_thread_item(
    table: &mut ThreadTable,
    state: &WorkbenchState,
    row: &Arc<ThreadRow>,
    expanded: &HashSet<ThreadKey>,
) {
    let index = table.threads.len();
    let key = row.key();
    table.thread_pos.insert(key.clone(), index);
    let side_count = row.side_chats.len();
    let show_sides = expanded.contains(&key) && side_count > 0;
    let row_key = table.row_key_for(row.host_id, &row.thread.thread_id);
    table.row_keys.push(row_key);
    table.items.push(Item::Thread {
        thread: index,
        expanded: show_sides,
    });
    if show_sides {
        for (side_idx, side) in row.side_chats.iter().enumerate() {
            let side_key = table.row_key_for(side.host_id, &side.chat_id);
            table.row_keys.push(side_key);
            table.items.push(Item::SideThread {
                thread: index,
                side: side_idx,
                last: side_idx + 1 == side_count,
            });
        }
    }
    table.threads.push(TableThread::new(state, row));
}

fn row_matches_listing(
    state: &WorkbenchState,
    row: &Arc<ThreadRow>,
    listing: &Listing<'_>,
) -> bool {
    let thread = &row.thread;
    let query = listing.query;
    let found = query.is_empty()
        || state.listed_title(thread).to_lowercase().contains(query)
        || project_label(thread).to_lowercase().contains(query)
        || row.side_chats.iter().any(|side| {
            state
                .shown_chat_title(&side.chat_id)
                .to_lowercase()
                .contains(query)
        });
    let linked =
        !listing.has_pull_request || state.thread_pull_requests(&row.chat_ids).next().is_some();
    if !found || !linked || !listing.project.shows(thread) || !listing.host.shows_row(row) {
        return false;
    }
    let status = state.listed_thread_status(row);
    let side_statuses: Vec<Option<Status>> = row
        .side_chats
        .iter()
        .map(|side| state.side_chat_status(side.host_id, side))
        .collect();
    listing.filter.shows_thread(status, &side_statuses)
}
