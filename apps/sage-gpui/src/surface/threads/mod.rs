mod board;
pub(super) mod details;
pub(super) mod filter;
mod graph;
pub(super) mod inputs;
mod keys;
mod layout;
mod mark_all_done;
mod menus;
mod order;
mod peeked;
mod rows;
mod saved_views;
mod subagent_row;
pub(super) mod table;
mod toolbar;
mod view;

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, Focusable as _, Subscription, Task, Window,
    point, px,
};
use gpui_component::input::{InputEvent, InputState};
use sage_workbench_store::ThreadOrder;

use self::board::{Board, Grouping};
use self::details::{SubagentLine, ThreadDetails};
pub(super) use self::filter::project_label;
use self::filter::{ProjectFilter, ThreadFilter};
pub(super) use self::inputs::Inputs;
use self::saved_views::SavedViews;
use self::table::{Item, Listing, ThreadTable};
use super::peek::Peek;
use super::row_list::{ListPage, RowList};
use super::thread_menu::{open_in_agent, toggle_done};
use crate::loading::DelayedLoadTracker;
use crate::popover::{BoundsCell, PopoverAnchor};
use crate::state::{SubagentTranscriptRequest, SurfacePage, WorkbenchState};
use crate::ui::Status;

const ROWS_LOADED_AHEAD: usize = 12;

pub(super) struct ThreadsPage {
    state: Entity<WorkbenchState>,
    list: RowList,
    search: Entity<InputState>,
    filter: ThreadFilter,
    project: ProjectFilter,
    has_pull_request: bool,
    order: ThreadOrder,
    load_order: Option<Task<()>>,
    expanded: HashSet<String>,
    peek: Entity<Peek>,
    table: ThreadTable,
    details: HashMap<String, Rc<ThreadDetails>>,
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
        let near = if self.board.shown {
            self.board.threads_near(&self.table)
        } else {
            let first = self.visible.start.saturating_sub(ROWS_LOADED_AHEAD);
            let last = self.visible.end.max(1) + ROWS_LOADED_AHEAD;
            self.table.threads_in(first..last)
        };
        self.state.update(cx, |state, cx| {
            state.ensure_thread_list(cx);
            state.ensure_threads(
                near.iter()
                    .map(|row| (&*row.thread.project_id, &*row.thread.thread_id)),
                cx,
            );
        });

        let state = self.state.read(cx);
        let mut changed = opened;
        self.details.retain(|id, _| {
            self.expanded.contains(id) || near.iter().any(|row| row.thread.thread_id == *id)
        });
        for row in near {
            let id = &row.thread.thread_id;
            let Some(summary) = state.thread_summary(id) else {
                continue;
            };
            let known = self.details.get(id);
            if known.is_none_or(|known| !Arc::ptr_eq(&known.summary, summary)) {
                let details = ThreadDetails::new(summary.clone());
                self.details.insert(id.clone(), Rc::new(details));
                changed = true;
            }
        }
        let current = self
            .drawn_from
            .as_ref()
            .is_some_and(|inputs| inputs.still_match(state));
        let loading = !state.thread_list().loaded() && state.thread_list().error().is_none();
        self.loading
            .sync(loading, None, cx, |this| &mut this.loading);
        if changed || !current {
            self.rebuild(cx);
            self.sync(cx);
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        self.drawn_from = Some(Inputs::capture(state));
        let rows = state.thread_list().rows();
        self.expanded
            .retain(|id| rows.iter().any(|row| row.thread.thread_id == *id));

        let first = self.list.first_shown();
        let query = self.search.read(cx).value().trim().to_lowercase();
        let listed_below_rows = if self.board.shown {
            &HashSet::new()
        } else {
            &self.expanded
        };
        self.table = ThreadTable::build(
            state,
            &Listing {
                filter: self.filter,
                project: &self.project,
                has_pull_request: self.has_pull_request,
                query: &query,
                order: self.order,
            },
            listed_below_rows,
            &self.details,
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
        self.list.selected = self.peeked(cx).map(|thread| thread.thread_id.clone());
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

    fn show_board(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.board.shown != shown {
            self.board.shown = shown;
            self.list.refocus();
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
        self.has_pull_request = false;
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        self.show_from_top(cx);
    }

    fn set_expanded(&mut self, thread_id: &str, expanded: bool, cx: &mut Context<Self>) {
        let changed = if expanded {
            self.expanded.insert(thread_id.to_owned())
        } else {
            self.expanded.remove(thread_id)
        };
        if changed {
            self.rebuild(cx);
        }
    }

    fn collapse_all(&mut self, cx: &mut Context<Self>) {
        self.expanded.clear();
        self.rebuild(cx);
    }

    fn toggle_done(&mut self, thread_id: &str, cx: &mut Context<Self>) {
        toggle_done(&self.state, thread_id, cx);
        self.list.refocus();
        cx.notify();
    }

    fn open_subagent(
        &self,
        project_id: &str,
        thread_id: &str,
        line: &SubagentLine,
        cx: &mut Context<Self>,
    ) {
        let delegated = line.delegated.as_ref();
        let parent = delegated
            .filter(|agent| agent.depth <= 1)
            .map_or(thread_id, |agent| agent.parent_chat_id.as_str());
        self.state.update(cx, |state, cx| {
            if !state.open_chat_in_agent(project_id, parent.to_owned(), cx) {
                return;
            }
            let Some(agent) = delegated else {
                return;
            };
            let request = SubagentTranscriptRequest {
                parent_chat_id: agent.parent_chat_id.clone(),
                item_id: agent.subthread_id.clone(),
                child_thread_id: agent.subthread_id.clone(),
                role_label: agent.title.clone(),
                identity: state.resolve_sagerun_subagent_identity(agent),
                ui_state: sage_ui_model::SubagentUiState::from_sagerun(
                    agent.state.as_str(),
                    agent.wait_reason.map(|reason| reason.as_str()),
                ),
                state_reason: agent.state_reason.clone(),
                stalled: agent.stalled,
            };
            state.open_subagent(request, cx);
        });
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
        let item = &self.table.items[index];
        let thread = &self.table.threads[item.thread()].row.thread;
        match item {
            Item::Thread(_) => open_in_agent(&self.state, thread, cx),
            Item::Subagent { details, line, .. } => {
                let line = &details.subagents[*line];
                self.open_subagent(&thread.project_id, &thread.thread_id, line, cx);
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
        self.visible = range;
        let page = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = page.update(cx, |page, cx| {
                page.sync(cx);
                cx.notify();
            });
        });
    }

    fn has_menu(&self, key: &str) -> bool {
        let index = self.list.index_of(key);
        index.is_some_and(|index| matches!(self.table.items[index], Item::Thread(_)))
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
