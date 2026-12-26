use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    Div, FontWeight, ParentElement as _, Pixels, SharedString, Size, Styled as _, div, px, size,
};
use gpui_component::h_flex;
use sage_host_protocol::id::HostId;
use sage_ui_model::HarnessMark;

use super::super::row_details::RowDetails;
use super::details::{ThreadDetails, one_line};
use super::filter::{HostFilter, ProjectFilter, ThreadFilter, project_label};
use super::order::ThreadOrder;
use super::{Status, WorkbenchState};
use crate::agent::thread_mark;
use crate::shell::{display_chat_title, first_line};
use crate::state::ThreadRow;
use crate::theme::SagePalette;
use crate::ui::unread_dot;

pub(super) const THREAD_ROW_PX: f32 = 63.0;
pub(super) const SUBAGENT_ROW_PX: f32 = 45.0;
pub(super) const HOST_HEADER_PX: f32 = 34.0;

#[derive(Default)]
pub(super) struct ThreadTable {
    pub(super) threads: Vec<TableThread>,
    pub(super) items: Vec<Item>,
    pub(super) sizes: Rc<Vec<Size<Pixels>>>,
    pub(super) counts: [usize; ThreadFilter::EACH.len()],
    pub(super) projects: Vec<(ProjectFilter, SharedString)>,
    pub(super) hosts: Vec<(HostId, SharedString, bool)>,
}

pub(in crate::surface) struct TableThread {
    pub(in crate::surface) row: Arc<ThreadRow>,
    pub(in crate::surface) title: SharedString,
    pub(in crate::surface) project: SharedString,
    pub(in crate::surface) host_name: SharedString,
    pub(in crate::surface) mark: Option<HarnessMark>,
    pub(in crate::surface) status: Option<Status>,
    pub(in crate::surface) status_after_move: Option<Status>,
    pub(in crate::surface) done: bool,
    pub(in crate::surface) question: Option<SharedString>,
}

impl TableThread {
    pub(in crate::surface) fn new(state: &WorkbenchState, row: &Arc<ThreadRow>) -> Self {
        let thread = &row.thread;
        let status = state.listed_thread_status(row);
        Self {
            title: display_chat_title(&thread.title).into(),
            project: project_label(thread).to_owned().into(),
            host_name: state.host_display_name(&row.host_id).into(),
            mark: thread_mark(state, thread),
            status,
            status_after_move: state.status_after_done_toggle(row),
            done: state.done_chat_ids.contains(&thread.thread_id),
            question: (status == Some(Status::NeedsInput))
                .then(|| state.open_requests_question_in(row.host_id, &row.chat_ids))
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
        details: Option<&ThreadDetails>,
    ) -> SharedString {
        let result = || details?.result.clone();
        if let Some(question) = &self.question {
            question.clone()
        } else if state
            .thread_load_error(&self.row.thread.thread_id)
            .is_some()
        {
            "Couldn't load the latest update".into()
        } else if self.status == Some(Status::Running) {
            result().unwrap_or_else(|| "Working…".into())
        } else if let Some(unsent) =
            (self.row.side_chats.iter()).find_map(|side| state.unsent_side_text(side))
        {
            unsent.into()
        } else {
            let draft = || state.typed_text(&self.row.thread.thread_id);
            result()
                .or_else(|| {
                    let never_sent = self.row.rail.is_none() && !self.done && self.row.loaded;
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
    Thread(usize),
    Subagent {
        thread: usize,
        details: Rc<ThreadDetails>,
        line: usize,
    },
}

impl Item {
    pub(super) const fn thread_opt(&self) -> Option<usize> {
        match self {
            Self::HostHeader { .. } => None,
            Self::Thread(thread) | Self::Subagent { thread, .. } => Some(*thread),
        }
    }

    pub(super) const fn thread(&self) -> usize {
        match self {
            Self::HostHeader { .. } => 0,
            Self::Thread(thread) | Self::Subagent { thread, .. } => *thread,
        }
    }

    const fn height(&self) -> f32 {
        match self {
            Self::HostHeader { .. } => HOST_HEADER_PX,
            Self::Thread(_) => THREAD_ROW_PX,
            Self::Subagent { .. } => SUBAGENT_ROW_PX,
        }
    }
}

impl ThreadTable {
    pub(super) fn build(
        state: &WorkbenchState,
        listing: &Listing<'_>,
        expanded: &HashSet<String>,
        details: &HashMap<String, Rc<ThreadDetails>>,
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
        let mut table = Self {
            projects: rows
                .iter()
                .map(|row| (project_label(&row.thread), &row.thread))
                .map(|(name, thread)| {
                    (
                        name,
                        thread.project_name.is_some().then_some(&thread.project_id),
                    )
                })
                .collect::<BTreeSet<_>>()
                .into_iter()
                .map(|(name, id)| {
                    let project = id.map_or(ProjectFilter::NoProject, |id| {
                        ProjectFilter::Project(id.clone())
                    });
                    (project, name.to_owned().into())
                })
                .collect(),
            hosts,
            ..Self::default()
        };
        let query = listing.query;
        let mut rows: Vec<_> = rows.iter().collect();
        listing.order.arrange(&mut rows);
        let mut filtered: Vec<(&Arc<ThreadRow>, Option<Status>)> = Vec::new();
        for row in rows {
            let thread = &row.thread;
            let title = display_chat_title(&thread.title);
            let name = project_label(thread);
            let found = query.is_empty()
                || title.to_lowercase().contains(query)
                || name.to_lowercase().contains(query);
            let linked = !listing.has_pull_request
                || state.thread_pull_requests(&row.chat_ids).next().is_some();
            if !found
                || !linked
                || !listing.project.shows(thread)
                || !listing.host.shows(row.host_id)
            {
                continue;
            }
            let status = state.listed_thread_status(row);
            for (count, each) in table.counts.iter_mut().zip(ThreadFilter::EACH) {
                *count += usize::from(each.shows(status));
            }
            if !listing.filter.shows(status) {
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
                    push_thread_item(&mut table, state, row, expanded, details);
                }
            }
        } else {
            for (row, _) in filtered {
                push_thread_item(&mut table, state, row, expanded, details);
            }
        }
        table.sizes = Rc::new(
            table
                .items
                .iter()
                .map(|item| size(px(0.0), px(item.height())))
                .collect(),
        );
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

    pub(super) fn host_filter_name(&self, host: &HostFilter) -> SharedString {
        match host {
            HostFilter::All => "All hosts".into(),
            HostFilter::Host(host_id) => self.host_display_name(host_id),
        }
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
            Item::Thread(thread) => &self.threads[*thread].row.thread.thread_id,
            Item::Subagent { details, line, .. } => &details.subagents[*line].id,
        }
    }

    pub(super) fn index_of(&self, key: &str) -> Option<usize> {
        (0..self.items.len()).find(|&index| self.key(index) == key)
    }

    pub(super) fn top_of(&self, index: usize) -> f32 {
        self.items[..index].iter().map(Item::height).sum()
    }

    pub(super) fn anchor(&self, scrolled: f32) -> Option<(String, f32)> {
        if scrolled <= 0.0 {
            return None;
        }
        let mut top = 0.0;
        let index = self.items.iter().position(|item| {
            top += item.height();
            top > scrolled
        })?;
        let offset = scrolled - (top - self.items[index].height());
        Some((self.key(index).to_owned(), offset))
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
    details: &HashMap<String, Rc<ThreadDetails>>,
) {
    let index = table.threads.len();
    table.items.push(Item::Thread(index));
    if expanded.contains(&row.thread.thread_id)
        && let Some(details) = details.get(&row.thread.thread_id)
    {
        let lines = 0..details.subagents.len();
        table.items.extend(lines.map(|line| Item::Subagent {
            thread: index,
            details: details.clone(),
            line,
        }));
    }
    table.threads.push(TableThread::new(state, row));
}
