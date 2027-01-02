mod board;
mod connector;
pub(super) mod details;
pub(super) mod filter;
pub(super) mod inputs;
mod keys;
mod layout;
mod mark_all_done;
mod menus;
mod order;
mod peeked;
mod rows;
mod saved_views;
mod side_thread_row;
pub(super) mod table;
mod toolbar;
mod view;

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, Focusable as _, Subscription, Task, Window,
    point, px,
};
use gpui_component::input::{InputEvent, InputState};
use sage_workbench_store::ThreadOrder;

use self::board::{Board, Grouping};
use self::details::{ThreadDetails, refresh_details_by_key};
pub(super) use self::filter::project_label;
use self::filter::{ProjectFilter, ThreadFilter};
pub(super) use self::inputs::Inputs;
use self::saved_views::SavedViews;
use self::side_thread_row::open_side_thread;
use self::table::{Item, Listing, ThreadTable};
use super::host_filter::{HostChoice, HostFilter, HostFiltered};
use super::peek::Peek;
use super::row_list::{ListPage, RowList};
use super::thread_menu::{open_in_agent, toggle_done};
use sage_gpui_core::loading::DelayedLoadTracker;
use sage_gpui_core::popover::{BoundsCell, PopoverAnchor};
use sage_gpui_core::state::{SurfacePage, ThreadKey, ThreadListChange, WorkbenchState};
use sage_gpui_core::ui::Status;

const LOAD_MORE_LOOKAHEAD: usize = 8;

pub(super) struct ThreadsPage {
    state: Entity<WorkbenchState>,
    list: RowList,
    search: Entity<InputState>,
    filter: ThreadFilter,
    project: ProjectFilter,
    host: HostChoice,
    list_group_by_host: bool,
    has_pull_request: bool,
    order: ThreadOrder,
    load_order: Option<Task<()>>,
    expanded: HashSet<ThreadKey>,
    peek: Entity<Peek>,
    table: ThreadTable,
    details: HashMap<ThreadKey, Rc<ThreadDetails>>,
    drawn_from: Option<Inputs>,
    visible: Range<usize>,
    bounds: BoundsCell,
    project_button: BoundsCell,
    grouping_button: BoundsCell,
    order_button: BoundsCell,
    board: Board,
    saved_views: SavedViews,
    loading: DelayedLoadTracker,
    _subscriptions: [Subscription; 4],
}

impl ThreadsPage {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search threads and projects…"));
        let saved_views = SavedViews::new(window, cx);
        let peek = cx.new(|cx| Peek::new(state.clone(), window, cx));
        let _subscriptions = [
            saved_views.save_on_enter(window, cx),
            cx.subscribe_in(&peek, window, Self::on_peek_event),
            cx.observe(&state, |this, _, cx| this.sync(cx)),
            cx.subscribe_in(
                &search,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => this.show_from_top(cx),
                    InputEvent::PressEnter { .. } => {
                        window.focus(&this.list.focus, cx);
                        this.select(0, window, cx);
                    }
                    _ => {}
                },
            ),
        ];
        let mut page = Self {
            state,
            list: RowList::new(cx),
            search,
            filter: ThreadFilter::default(),
            project: ProjectFilter::default(),
            host: HostChoice::default(),
            list_group_by_host: false,
            has_pull_request: false,
            order: ThreadOrder::default(),
            load_order: None,
            expanded: HashSet::new(),
            peek,
            table: ThreadTable::default(),
            details: HashMap::new(),
            drawn_from: None,
            visible: 0..0,
            bounds: BoundsCell::default(),
            project_button: BoundsCell::default(),
            grouping_button: BoundsCell::default(),
            order_button: BoundsCell::default(),
            board: Board::new(),
            saved_views,
            loading: DelayedLoadTracker::default(),
            _subscriptions,
        };
        page.sync(cx);
        page
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let (showing, opened) = self.track_showing(cx);
        if !showing {
            return;
        }
        if opened {
            self.load_order(cx);
        }
        // `#1397`: Never fetch outcome bodies for collapsed Surface rows. Only load
        // details on demand for explicitly expanded rows (and Peek handles its own selection).
        let expanded_rows: Vec<_> = self
            .expanded
            .iter()
            .filter_map(|key| self.table.thread_index_of(key))
            .map(|idx| self.table.threads[idx].row.clone())
            .collect();
        self.ensure_expanded_details(&expanded_rows, cx);

        let peeked_key = self.peeked(cx).map(super::peek::PeekedThread::key);
        let state = self.state.read(cx);
        let mut shown_for_details = expanded_rows;
        if let Some(key) = &peeked_key
            && let Some(row) = state.thread_list().row_by_key(key)
        {
            shown_for_details.push(row.clone());
        }
        let changed = refresh_details_by_key(
            &mut self.details,
            &shown_for_details,
            |key| self.expanded.contains(key) || peeked_key.as_ref() == Some(key),
            state,
        );
        let current = self
            .drawn_from
            .as_ref()
            .is_some_and(|inputs| inputs.still_match(state));
        let only_list_changed = self
            .drawn_from
            .as_ref()
            .is_some_and(|inputs| inputs.only_thread_list_changed(state));
        let in_place_keys: Option<Vec<ThreadKey>> = match state.thread_list().last_change() {
            ThreadListChange::InPlace(keys) if only_list_changed => Some(keys.to_vec()),
            _ => None,
        };
        let loading = !state.thread_list().loaded() && state.thread_list().error().is_none();
        self.loading
            .sync(loading, None, cx, |this| &mut this.loading);
        if !opened
            && !changed
            && !current
            && let Some(keys) = in_place_keys
            && self.try_patch_in_place(&keys, cx)
        {
            return;
        }
        if opened || changed || !current {
            self.rebuild(cx);
            self.sync(cx);
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        self.drawn_from = Some(Inputs::capture(state));
        let rows = state.thread_list().rows();
        self.expanded.retain(|key| {
            rows.iter()
                .any(|row| row.host_id == key.host_id && row.thread.thread_id == key.thread_id)
        });

        let first = self.list.first_shown();
        let query = self.search.read(cx).value().trim().to_lowercase();
        let empty = HashSet::new();
        let listed_below_rows = if self.board.shown {
            &empty
        } else {
            &self.expanded
        };
        self.table = ThreadTable::build(
            state,
            &Listing {
                filter: self.filter,
                project: &self.project,
                host: self.host.shown,
                group_by_host: self.list_group_by_host,
                has_pull_request: self.has_pull_request,
                query: &query,
                order: self.order,
            },
            listed_below_rows,
        );
        let kept = self.peeked(cx).and(self.list.selected.clone());
        let rows = self.table.items.iter().enumerate();
        let rows: Vec<_> = rows
            .map(|(index, item)| (Some(self.table.key(index).to_owned()), item.height()))
            .collect();
        self.set_rows(rows.into_iter(), cx);
        self.list.selected = kept.or(self.list.selected.take());
        self.arrange_board(cx);
        self.list.scroll_back_to(first);
        self.sync_peek_steps(cx);
        cx.notify();
    }

    fn show_from_top(&mut self, cx: &mut Context<Self>) {
        self.list.selected = self
            .peeked(cx)
            .map(|thread| self.table.row_key_for(thread.host_id, &thread.thread_id));
        self.list.last_index = 0;
        self.list.scroll.set_offset(point(px(0.0), px(0.0)));
        self.visible = 0..0;
        self.board.scroll_to_start();
        self.rebuild(cx);
        self.sync(cx);
    }

    fn set_filter(&mut self, filter: ThreadFilter, cx: &mut Context<Self>) {
        if self.filter != filter {
            self.filter = filter;
            self.show_from_top(cx);
        }
    }

    fn set_project(&mut self, project: ProjectFilter, cx: &mut Context<Self>) {
        if self.project != project {
            self.project = project;
            self.show_from_top(cx);
        }
    }

    fn set_list_group_by_host(&mut self, group: bool, cx: &mut Context<Self>) {
        if self.list_group_by_host != group {
            self.list_group_by_host = group;
            self.show_from_top(cx);
        }
    }

    fn show_board(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.board.shown != shown {
            self.board.shown = shown;
            self.take_keyboard(cx);
            self.show_from_top(cx);
        }
    }

    fn set_grouping(&mut self, grouping: Grouping, cx: &mut Context<Self>) {
        if self.board.grouping != grouping {
            self.board.grouping = grouping;
            self.show_from_top(cx);
        }
    }

    pub(super) fn show_all_in(
        &mut self,
        project: ProjectFilter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.filter = ThreadFilter::All;
        self.project = project;
        self.host.shown = HostFilter::All;
        self.has_pull_request = false;
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        self.show_from_top(cx);
    }

    fn set_expanded(&mut self, key: ThreadKey, expanded: bool, cx: &mut Context<Self>) {
        let changed = if expanded {
            self.expanded.insert(key)
        } else {
            self.expanded.remove(&key)
        };
        if changed {
            self.rebuild(cx);
            self.sync(cx);
        }
    }

    fn collapse_all(&mut self, cx: &mut Context<Self>) {
        self.expanded.clear();
        self.rebuild(cx);
    }

    fn toggle_done(&mut self, thread_id: &str, cx: &mut Context<Self>) {
        toggle_done(&self.state, thread_id, cx);
        self.take_keyboard(cx);
    }

    fn search_focused(&self, window: &Window, cx: &Context<Self>) -> bool {
        self.search.focus_handle(cx).is_focused(window)
    }
}

impl ListPage for ThreadsPage {
    const PAGE: SurfacePage = SurfacePage::Threads;

    fn state(&self) -> &Entity<WorkbenchState> {
        &self.state
    }

    fn list(&self) -> &RowList {
        &self.list
    }

    fn list_mut(&mut self) -> &mut RowList {
        &mut self.list
    }

    fn open(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(index) = self.list.index_of(key) else {
            return;
        };
        match &self.table.items[index] {
            Item::HostHeader { .. } => {}
            Item::Thread { thread, .. } => {
                open_in_agent(&self.state, &self.table.threads[*thread].row.thread, cx);
            }
            Item::SideThread { thread, side, .. } => {
                let side = &self.table.threads[*thread].row.side_chats[*side];
                open_side_thread(self, side, cx);
            }
        }
    }

    fn render_row(&self, index: usize, window: &Window, cx: &Context<Self>) -> AnyElement {
        self.render_item(index, window, cx)
    }

    fn place_row(row: AnyElement) -> AnyElement {
        row
    }

    fn rows_drawn(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        let measuring = range == (0..1) && self.table.items.len() > 1;
        if measuring || self.visible == range {
            return;
        }
        self.visible = range.clone();
        let near_end = !self.table.items.is_empty()
            && range.end + LOAD_MORE_LOOKAHEAD >= self.table.items.len();
        let page = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = page.update(cx, |page, cx| {
                if near_end && page.state.read(cx).thread_list().has_more_pages() {
                    page.state
                        .update(cx, |state, cx| state.load_more_threads(cx));
                }
                page.sync(cx);
                cx.notify();
            });
        });
    }

    fn has_menu(&self, key: &str) -> bool {
        let index = self.list.index_of(key);
        index.is_some_and(|index| matches!(self.table.items[index], Item::Thread { .. }))
    }

    fn is_typing(&self, window: &Window, cx: &Context<Self>) -> bool {
        self.search_focused(window, cx) || self.peek.read(cx).is_typing(window, cx)
    }

    fn anchor_of(&self, index: usize, cx: &mut Context<Self>) -> Option<PopoverAnchor> {
        self.reveal(index, cx);
        if self.board.shown {
            self.anchor_under_selected_card()
        } else {
            Some(self.list.anchor_under(index))
        }
    }
}

impl HostFiltered for ThreadsPage {
    const HOST_BUTTON: &str = "threads-host";

    fn host_choice(&self) -> &HostChoice {
        &self.host
    }

    fn show_host(&mut self, shown: HostFilter, cx: &mut Context<Self>) {
        if self.host.shown != shown {
            self.host.shown = shown;
            self.show_from_top(cx);
        }
    }
}
