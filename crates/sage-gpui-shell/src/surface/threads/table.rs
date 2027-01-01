use std::collections::{BTreeMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{Div, FontWeight, ParentElement as _, SharedString, Styled as _, div, px};
use gpui_component::h_flex;
use sage_host_protocol::id::HostId;
use sage_ui_model::HarnessMark;
use sage_workbench_store::ThreadOrder;

use super::super::host_filter::HostFilter;
use super::super::row_details::RowDetails;
use super::details::{ThreadDetails, one_line};
use super::filter::{ProjectFilter, ThreadFilter, project_label};
use super::order::arrange;
use super::{Status, WorkbenchState};
use crate::shell::first_line;
use sage_gpui_chat::agent::thread_mark;
use sage_gpui_core::state::ThreadRow;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::unread_dot;

pub(super) const THREAD_ROW_PX: f32 = 63.0;
pub(super) const EXPANDED_PARENT_PX: f32 = 67.0;
pub(super) const SUB_THREAD_ROW_PX: f32 = 42.0;
pub(super) const LAST_SUB_THREAD_ROW_PX: f32 = 46.0;
pub(super) const HOST_HEADER_PX: f32 = 34.0;

#[derive(Default)]
pub(super) struct ThreadTable {
    pub(super) threads: Vec<TableThread>,
    pub(super) items: Vec<Item>,
    pub(super) counts: [usize; ThreadFilter::EACH.len()],
    pub(super) projects: Vec<(ProjectFilter, SharedString)>,
    pub(super) hosts: Vec<(HostId, SharedString, bool)>,
}

pub(in crate::surface) struct TableThread {
    pub(in crate::surface) row: Arc<ThreadRow>,
    pub(in crate::surface) title: SharedString,
    pub(in crate::surface) spoken_title: SharedString,
    pub(in crate::surface) project: SharedString,
    pub(in crate::surface) host_name: SharedString,
    pub(in crate::surface) mark: Option<HarnessMark>,
    pub(in crate::surface) status: Option<Status>,
    pub(in crate::surface) status_after_move: Option<Status>,
    pub(in crate::surface) words_without_status: &'static str,
    pub(in crate::surface) out_of_reach: bool,
    pub(in crate::surface) done: bool,
    pub(in crate::surface) question: Option<SharedString>,
}

impl TableThread {
    pub(in crate::surface) fn new(state: &WorkbenchState, row: &Arc<ThreadRow>) -> Self {
        let thread = &row.thread;
        let status = state.listed_thread_status(row);
        Self {
            title: state.listed_title(thread).into(),
            spoken_title: state.spoken_title(row).into(),
            project: project_label(thread).to_owned().into(),
            host_name: state.host_display_name(&row.host_id).into(),
            mark: thread_mark(state, thread),
            status,
            status_after_move: state.status_after_done_toggle(row),
            words_without_status: state.words_without_status(row),
            out_of_reach: state.is_out_of_reach(row),
            done: state.done_chat_ids.contains(&thread.thread_id),
            question: (status == Some(Status::NeedsInput))
                .then(|| state.open_requests_question_in_row(row))
                .flatten()
                .map(one_line),
            row: row.clone(),
        }
    }

    pub(in crate::surface) fn shows_unread(&self) -> bool {
        self.row.unread && !self.done
    }

    pub(in crate::surface) fn latest_update(
        &self,
        state: &WorkbenchState,
        details: Option<&Rc<ThreadDetails>>,
    ) -> SharedString {
        let result = || details?.result.clone();
        if let Some(question) = &self.question {
            question.clone()
        } else if let Some(known) = result() {
            known
        } else if state
            .thread_load_error(&self.row.thread.thread_id)
            .is_some()
        {
            "Could not load the latest update".into()
        } else if self.status == Some(Status::Running) {
            "Working…".into()
        } else {
            let unsent_side_text = || {
                let mut side_chats = self.row.side_chats.iter();
                side_chats.find_map(|side| state.unsent_side_text(side))
            };
            let draft = || state.typed_text(&self.row.thread.thread_id);
            unsent_side_text()
                .map(Into::into)
                .or_else(|| {
                    let never_sent = self.row.rail.is_none() && !self.done && self.row.ever_loaded;
                    never_sent.then(|| match first_line(&draft()) {
                        text if text.is_empty() => "Not sent".into(),
                        text => format!("Not sent: {text}").into(),
                    })
                })
                .unwrap_or_default()
        }
    }
}

pub(in crate::surface) fn thread_title(
    thread: &TableThread,
    details: RowDetails,
    palette: &SagePalette,
) -> Div {
    let color = if thread.shows_unread() {
        palette.text_primary
    } else {
        palette.text_body
    };
    h_flex()
        .min_w_0()
        .gap(px(7.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(div().min_w_0().truncate().child(thread.title.clone()))
        .children(unread_dot(
            &thread.row.thread.thread_id,
            thread.shows_unread() && details.status,
            palette,
        ))
}

pub(super) struct Listing<'a> {
    pub(super) filter: ThreadFilter,
    pub(super) project: &'a ProjectFilter,
    pub(super) host: HostFilter,
    pub(super) group_by_host: bool,
    pub(super) has_pull_request: bool,
    pub(super) query: &'a str,
    pub(super) order: ThreadOrder,
}

pub(super) enum Item {
    HostHeader {
        host_id: HostId,
        label: SharedString,
        connected: bool,
        count: usize,
    },
    Thread {
        thread: usize,
        expanded: bool,
    },
    SideThread {
        thread: usize,
        side: usize,
        last: bool,
    },
}

impl Item {
    pub(super) const fn thread_opt(&self) -> Option<usize> {
        match self {
            Self::HostHeader { .. } => None,
            Self::Thread { thread, .. } | Self::SideThread { thread, .. } => Some(*thread),
        }
    }

    pub(super) const fn thread(&self) -> usize {
        match self {
            Self::HostHeader { .. } => 0,
            Self::Thread { thread, .. } | Self::SideThread { thread, .. } => *thread,
        }
    }

    pub(super) const fn height(&self) -> f32 {
        match self {
            Self::HostHeader { .. } => HOST_HEADER_PX,
            Self::Thread { expanded: true, .. } => EXPANDED_PARENT_PX,
            Self::Thread {
                expanded: false, ..
            } => THREAD_ROW_PX,
            Self::SideThread { last: true, .. } => LAST_SUB_THREAD_ROW_PX,
            Self::SideThread { last: false, .. } => SUB_THREAD_ROW_PX,
        }
    }
}

impl ThreadTable {
    pub(super) fn build(
        state: &WorkbenchState,
        listing: &Listing<'_>,
        expanded: &HashSet<String>,
    ) -> Self {
        let rows = state.thread_list().rows();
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
        let hosts: Vec<(HostId, SharedString, bool)> = host_ids
            .into_iter()
            .map(|h| {
                (
                    h,
                    SharedString::from(state.host_display_name(&h)),
                    state.is_host_connected(&h),
                )
            })
            .collect();
        let named: BTreeMap<_, _> = rows
            .iter()
            .map(|row| {
                let thread = &row.thread;
                let id = thread.project_name.is_some().then_some(&thread.project_id);
                ((project_label(thread), id), row.host_id)
            })
            .collect();
        let mut table = Self {
            projects: named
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
                .collect(),
            hosts,
            ..Self::default()
        };
        let query = listing.query;
        let mut rows: Vec<_> = rows.iter().collect();
        arrange(listing.order, &mut rows);
        let mut filtered: Vec<(&Arc<ThreadRow>, Option<Status>)> = Vec::new();
        for row in rows {
            let thread = &row.thread;
            let title = state.listed_title(thread);
            let name = project_label(thread);
            let found = query.is_empty()
                || title.to_lowercase().contains(query)
                || name.to_lowercase().contains(query)
                || row.side_chats.iter().any(|side| {
                    state
                        .shown_chat_title(&side.chat_id)
                        .to_lowercase()
                        .contains(query)
                });
            let linked = !listing.has_pull_request
                || state.thread_pull_requests(&row.chat_ids).next().is_some();
            if !found || !linked || !listing.project.shows(thread) || !listing.host.shows_row(row) {
                continue;
            }
            let status = state.listed_thread_status(row);
            let side_statuses: Vec<Option<Status>> = row
                .side_chats
                .iter()
                .map(|side| state.side_chat_status(side.host_id, side))
                .collect();
            for (count, each) in table.counts.iter_mut().zip(ThreadFilter::EACH) {
                *count += usize::from(each.shows_thread(status, &side_statuses));
            }
            if !listing.filter.shows_thread(status, &side_statuses) {
                continue;
            }
            filtered.push((row, status));
        }

        if listing.group_by_host {
            let mut order_hosts: Vec<HostId> = table.hosts.iter().map(|(h, _, _)| *h).collect();
            for (row, _) in &filtered {
                if !order_hosts.contains(&row.host_id) {
                    order_hosts.push(row.host_id);
                }
            }
            for host_id in order_hosts {
                let count = filtered
                    .iter()
                    .filter(|(r, _)| r.host_id == host_id)
                    .count();
                if count == 0 {
                    continue;
                }
                let label = table.host_display_name(&host_id);
                let connected = table
                    .hosts
                    .iter()
                    .find(|(h, _, _)| *h == host_id)
                    .is_none_or(|(_, _, c)| *c);
                table.items.push(Item::HostHeader {
                    host_id,
                    label,
                    connected,
                    count,
                });
                for (row, _) in filtered.iter().filter(|(r, _)| r.host_id == host_id) {
                    push_thread_item(&mut table, state, row, expanded);
                }
            }
        } else {
            for (row, _) in filtered {
                push_thread_item(&mut table, state, row, expanded);
            }
        }
        table
    }

    pub(super) fn host_display_name(&self, host_id: &HostId) -> SharedString {
        self.hosts
            .iter()
            .find(|(id, _, _)| id == host_id)
            .map_or_else(
                || SharedString::from(host_id.to_string()),
                |(_, n, _)| n.clone(),
            )
    }

    pub(super) fn project_name(&self, project: &ProjectFilter) -> SharedString {
        if *project == ProjectFilter::All {
            return "All projects".into();
        }
        let named = self.projects.iter().find(|(each, _)| each == project);
        named.map_or_else(
            || "Project without threads".into(),
            |(_, name)| name.clone(),
        )
    }

    pub(super) fn key(&self, index: usize) -> &str {
        match &self.items[index] {
            Item::HostHeader { label, .. } => label.as_str(),
            Item::Thread { thread, .. } => &self.threads[*thread].row.thread.thread_id,
            Item::SideThread { thread, side, .. } => {
                &self.threads[*thread].row.side_chats[*side].chat_id
            }
        }
    }

    pub(super) fn threads_in(&self, items: Range<usize>) -> Vec<Arc<ThreadRow>> {
        let end = items.end.min(self.items.len());
        let mut threads: Vec<usize> = self.items[items.start.min(end)..end]
            .iter()
            .filter_map(Item::thread_opt)
            .collect();
        threads.dedup();
        threads
            .into_iter()
            .map(|thread| self.threads[thread].row.clone())
            .collect()
    }
}

fn push_thread_item(
    table: &mut ThreadTable,
    state: &WorkbenchState,
    row: &Arc<ThreadRow>,
    expanded: &HashSet<String>,
) {
    let index = table.threads.len();
    let side_count = row.side_chats.len();
    let show_sides = expanded.contains(&row.thread.thread_id) && side_count > 0;
    table.items.push(Item::Thread {
        thread: index,
        expanded: show_sides,
    });
    if show_sides {
        table
            .items
            .extend((0..side_count).map(|side| Item::SideThread {
                thread: index,
                side,
                last: side + 1 == side_count,
            }));
    }
    table.threads.push(TableThread::new(state, row));
}
