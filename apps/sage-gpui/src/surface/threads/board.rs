mod card;
mod keys;
mod lanes;

use std::sync::Arc;

use gpui::{Context, ListAlignment, ListOffset, ListState, Pixels, SharedString, point, px};
use gpui_component::VirtualListScrollHandle;
use sage_host_protocol::id::HostId;

use super::ThreadsPage;
use super::filter::{ProjectFilter, ThreadFilter};
use super::table::{TableThread, ThreadTable};
use crate::popover::PopoverAnchor;
use crate::state::{MAX_THREADS_PER_CALL, ThreadRow};
use crate::surface::page_menu::anchor_in_view;
use crate::ui::Status;

const CARDS_LOADED_ABOVE: isize = 4;
const CARDS_LOADED_BELOW: isize = 16;
const USUAL_CARD_PX: f32 = 169.0;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Grouping {
    #[default]
    Status,
    Project,
    Host,
}

impl Grouping {
    pub(super) const EACH: [Self; 3] = [Self::Status, Self::Project, Self::Host];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Status => "By status",
            Self::Project => "By project",
            Self::Host => "By host",
        }
    }

    pub(super) fn from_label(label: &str) -> Option<Self> {
        Self::EACH.into_iter().find(|each| each.label() == label)
    }
}

#[derive(Clone, PartialEq, Eq)]
enum LaneKey {
    Status(ThreadFilter),
    NotStarted,
    Project(ProjectFilter),
    Host(HostId),
}

impl LaneKey {
    fn takes(&self, status: Option<Status>) -> bool {
        match self {
            Self::Status(filter) => filter.shows(status),
            Self::NotStarted => status.is_none(),
            Self::Project(_) | Self::Host(_) => false,
        }
    }

    fn holds(&self, thread: &TableThread) -> bool {
        match self {
            Self::Project(project) => project.shows(&thread.row.thread),
            Self::Host(host_id) => thread.row.host_id == *host_id,
            _ => self.takes(thread.status),
        }
    }
}

struct Lane {
    key: LaneKey,
    title: SharedString,
    offline_cached: bool,
    threads: Vec<usize>,
    ids: Vec<String>,
    cards: ListState,
    width: Pixels,
}

impl Lane {
    fn shows_whole_last_card(&self) -> bool {
        let last = self.ids.len().saturating_sub(1);
        let bottom = self.cards.viewport_bounds().bottom() + px(1.0);
        self.cards.logical_scroll_top().item_ix >= last
            || self
                .cards
                .bounds_for_item(last)
                .is_some_and(|card| card.bottom() <= bottom)
    }

    fn fit_scrollbar_to_width(&mut self, width: Pixels) -> bool {
        let changed = self.width != width;
        if changed {
            self.width = width;
            let _ = self
                .cards
                .clone()
                .with_uniform_item_height(px(USUAL_CARD_PX));
        }
        changed
    }

    fn show(&self, ids: &[String], selected: Option<&String>) {
        if self.ids == ids {
            let keep_last_in_view = selected == ids.last() && self.shows_whole_last_card();
            self.cards.remeasure();
            if keep_last_in_view {
                self.cards.scroll_to_end();
            }
            return;
        }
        let mut top = self.cards.logical_scroll_top();
        let moved_to = self
            .ids
            .get(top.item_ix)
            .and_then(|top| ids.iter().position(|id| id == top));
        if top != ListOffset::default() {
            top.item_ix = moved_to.unwrap_or(top.item_ix).min(ids.len());
        }
        self.cards
            .reset_with_uniform_height(ids.len(), px(USUAL_CARD_PX));
        self.cards.scroll_to(top);
    }
}

pub(super) struct Board {
    pub(super) shown: bool,
    pub(super) grouping: Grouping,
    lanes: Vec<Lane>,
    scroll: VirtualListScrollHandle,
    top_cards: Vec<(usize, usize)>,
    follow_selected: bool,
}

impl Board {
    pub(super) fn new() -> Self {
        Self {
            shown: false,
            grouping: Grouping::default(),
            lanes: Vec::new(),
            scroll: VirtualListScrollHandle::new(),
            top_cards: Vec::new(),
            follow_selected: false,
        }
    }

    pub(super) const fn layout(&self) -> &'static str {
        if self.shown {
            self.grouping.label()
        } else {
            "List"
        }
    }

    pub(super) fn show_layout(&mut self, layout: &str) {
        let grouping = Grouping::from_label(layout);
        self.shown = grouping.is_some();
        self.grouping = grouping.unwrap_or(self.grouping);
    }

    pub(super) fn threads_near(&self, table: &ThreadTable) -> Vec<Arc<ThreadRow>> {
        (0..CARDS_LOADED_BELOW)
            .chain(-CARDS_LOADED_ABOVE..0)
            .flat_map(|offset| {
                self.top_cards.iter().filter_map(move |(lane, top)| {
                    let card = top.checked_add_signed(offset)?;
                    self.lanes.get(*lane)?.threads.get(card)
                })
            })
            .take(MAX_THREADS_PER_CALL)
            .map(|thread| table.threads[*thread].row.clone())
            .collect()
    }

    pub(super) fn scroll_to_start(&mut self) {
        self.lanes.clear();
        self.scroll.set_offset(point(px(0.0), px(0.0)));
    }

    fn destination(&self, thread: &TableThread) -> Option<usize> {
        let takes = |lane: &Lane| lane.key.takes(thread.status_after_move);
        let to = self.lanes.iter().position(takes)?;
        (!self.lanes[to].key.holds(thread)).then_some(to)
    }

    fn position(&self, thread: usize) -> Option<(usize, usize)> {
        self.lanes.iter().enumerate().find_map(|(lane, cards)| {
            let card = cards.threads.iter().position(|each| *each == thread)?;
            Some((lane, card))
        })
    }

    pub(super) fn thread_beside(&self, thread: usize, forward: bool) -> Option<usize> {
        let (lane, card) = self.position(thread)?;
        let beside = if forward {
            card + 1
        } else {
            card.checked_sub(1)?
        };
        self.lanes[lane].threads.get(beside).copied()
    }

    fn lane_keys(&self, filter: ThreadFilter, table: &ThreadTable) -> Vec<LaneKey> {
        use ThreadFilter::{All, Done, Inbox, Interrupted, Open, Running};
        if self.grouping == Grouping::Project {
            let projects = table.projects.iter();
            return projects
                .map(|(project, _)| LaneKey::Project(project.clone()))
                .collect();
        }
        if self.grouping == Grouping::Host {
            return table
                .hosts
                .iter()
                .map(|(host_id, _, _)| LaneKey::Host(*host_id))
                .collect();
        }
        if !matches!(filter, Open | All) {
            return vec![LaneKey::Status(filter)];
        }
        let mut lanes: Vec<_> = [Inbox, Running, Interrupted].map(LaneKey::Status).into();
        lanes.push(LaneKey::NotStarted);
        if filter == All {
            lanes.push(LaneKey::Status(Done));
        }
        lanes
    }
}

impl ThreadsPage {
    pub(super) fn arrange_board(&mut self, cx: &mut Context<Self>) {
        if !self.board.shown {
            self.board.lanes.clear();
            return;
        }
        let mut before = std::mem::take(&mut self.board.lanes);
        for key in self.board.lane_keys(self.filter, &self.table) {
            let threads = self.table.threads.iter().enumerate();
            let (threads, ids): (Vec<_>, Vec<_>) = threads
                .filter(|(_, thread)| key.holds(thread))
                .map(|(index, thread)| (index, thread.row.thread.thread_id.clone()))
                .unzip();
            if threads.is_empty() && !matches!(key, LaneKey::Status(_)) {
                continue;
            }
            let known = before.iter().position(|lane| lane.key == key);
            let (cards, width) = if let Some(known) = known {
                let lane = before.swap_remove(known);
                lane.show(&ids, self.selected.as_ref());
                (lane.cards, lane.width)
            } else {
                let cards = ListState::new(ids.len(), ListAlignment::Top, px(USUAL_CARD_PX));
                (cards, px(0.0))
            };
            let (title, offline_cached) = match &key {
                LaneKey::Status(filter) => (filter.label().into(), false),
                LaneKey::NotStarted => ("Not started".into(), false),
                LaneKey::Project(project) => (self.table.project_name(project), false),
                LaneKey::Host(host_id) => {
                    let connected = self
                        .table
                        .hosts
                        .iter()
                        .find(|(id, _, _)| id == host_id)
                        .is_none_or(|(_, _, conn)| *conn);
                    (self.table.host_display_name(host_id), !connected)
                }
            };
            self.board.lanes.push(Lane {
                key,
                title,
                offline_cached,
                threads,
                ids,
                cards,
                width,
            });
        }
        if std::mem::take(&mut self.board.follow_selected) {
            self.reveal_selected_card(cx);
        }
    }

    pub(super) fn board_move_hint(&self) -> Option<String> {
        let (lane, card) = self.selected_card()?;
        let thread = self.board.lanes[lane].threads[card];
        let to = self.board.destination(&self.table.threads[thread])?;
        let arrow = if to > lane { "→" } else { "←" };
        Some(format!(
            " · Shift+{arrow} to move to {}",
            self.board.lanes[to].title
        ))
    }

    fn selected_card(&self) -> Option<(usize, usize)> {
        let index = self.selected_index()?;
        self.board.position(self.table.items[index].thread())
    }

    pub(super) fn anchor_under_selected_card(&self) -> Option<PopoverAnchor> {
        let (lane, card) = self.selected_card()?;
        let cards = &self.board.lanes[lane].cards;
        let view = cards.viewport_bounds();
        let card = cards.bounds_for_item(card).unwrap_or(view);
        Some(anchor_in_view(view, card.bottom(), card.size.height))
    }

    fn move_card(&mut self, thread_id: &str, to: &LaneKey, cx: &mut Context<Self>) {
        let threads = &self.table.threads;
        let thread = threads
            .iter()
            .find(|thread| thread.row.thread.thread_id == thread_id);
        let lane = thread.and_then(|thread| self.board.destination(thread));
        if lane.is_some_and(|lane| self.board.lanes[lane].key == *to) {
            self.selected = Some(thread_id.to_owned());
            self.board.follow_selected = true;
            self.toggle_done(thread_id, cx);
        }
    }
}
