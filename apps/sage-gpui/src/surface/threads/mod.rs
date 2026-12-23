mod board;
pub(super) mod details;
pub(super) mod filter;
mod graph;
pub(super) mod inputs;
mod keys;
mod layout;
mod menus;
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
    AppContext as _, Context, Entity, FocusHandle, Focusable as _, Subscription, Task, Window,
    point, px,
};
use gpui_component::VirtualListScrollHandle;
use gpui_component::input::{InputEvent, InputState};
use sage_domain::chat::WorkbenchWindowMode;

use self::board::{Board, Grouping};
use self::details::{SubagentLine, ThreadDetails};
pub(super) use self::filter::project_label;
use self::filter::{ProjectFilter, ThreadFilter, ThreadOrder};
pub(super) use self::inputs::Inputs;
use self::menus::OpenMenu;
use self::saved_views::SavedViews;
pub(super) use self::table::thread_mark;
use self::table::{Item, Listing, ThreadTable};
use super::peek::Peek;
use super::thread_menu::{open_in_agent, toggle_done};
use crate::loading::DelayedLoadTracker;
use crate::popover::BoundsCell;
use crate::state::{SubagentTranscriptRequest, SurfacePage, WorkbenchState};
use crate::ui::Status;

const ROWS_LOADED_AHEAD: usize = 12;

pub(super) struct ThreadsPage {
    state: Entity<WorkbenchState>,
    list_focus: FocusHandle,
    menu_focus: FocusHandle,
    search: Entity<InputState>,
    filter: ThreadFilter,
    project: ProjectFilter,
    has_pull_request: bool,
    order: ThreadOrder,
    load_order: Option<Task<()>>,
    expanded: HashSet<String>,
    selected: Option<String>,
    last_index: usize,
    peek: Entity<Peek>,
    menu: Option<OpenMenu>,
    table: ThreadTable,
    details: HashMap<String, Rc<ThreadDetails>>,
    drawn_from: Option<Inputs>,
    scroll: VirtualListScrollHandle,
    visible: Range<usize>,
    bounds: BoundsCell,
    project_button: BoundsCell,
    grouping_button: BoundsCell,
    order_button: BoundsCell,
    board: Board,
    saved_views: SavedViews,
    loading: DelayedLoadTracker,
    showing: bool,
    focus_list: bool,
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
                        window.focus(&this.list_focus, cx);
                        this.select(0, window, cx);
                    }
                    _ => {}
                },
            ),
        ];
        let mut page = Self {
            state,
            list_focus: cx.focus_handle(),
            menu_focus: cx.focus_handle(),
            search,
            filter: ThreadFilter::default(),
            project: ProjectFilter::default(),
            has_pull_request: false,
            order: ThreadOrder::default(),
            load_order: None,
            expanded: HashSet::new(),
            selected: None,
            last_index: 0,
            peek,
            menu: None,
            table: ThreadTable::default(),
            details: HashMap::new(),
            drawn_from: None,
            scroll: VirtualListScrollHandle::new(),
            visible: 0..0,
            bounds: BoundsCell::default(),
            project_button: BoundsCell::default(),
            grouping_button: BoundsCell::default(),
            order_button: BoundsCell::default(),
            board: Board::new(),
            saved_views,
            loading: DelayedLoadTracker::default(),
            showing: false,
            focus_list: false,
            _subscriptions,
        };
        page.sync(cx);
        page
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let showing = state.window_mode == WorkbenchWindowMode::Surface
            && state.surface_page == SurfacePage::Threads;
        let opened = !std::mem::replace(&mut self.showing, showing) && showing;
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
        self.focus_list |= opened;
        if changed || !current {
            self.rebuild(cx);
            if self.board.shown {
                self.sync(cx);
            }
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        self.drawn_from = Some(Inputs::capture(state));
        let rows = state.thread_list().rows();
        self.expanded
            .retain(|id| rows.iter().any(|row| row.thread.thread_id == *id));

        let top = -f32::from(self.scroll.offset().y);
        let anchor = self.table.anchor(top);
        self.last_index = self.selected_index().unwrap_or(self.last_index);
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
        self.arrange_board(cx);
        if let Some((key, offset)) = anchor
            && let Some(index) = self.table.index_of(&key)
        {
            let top = self.table.top_of(index) + offset;
            self.scroll.set_offset(point(px(0.0), px(-top)));
        }
        self.sync_peek_steps(cx);
        if self.selected.is_some() && self.peeked(cx).is_none() {
            self.select_neighbor();
        }
        if let Some(OpenMenu::Thread { thread_id, .. }) = &self.menu
            && self.table.index_of(thread_id).is_none()
        {
            self.close_menu(cx);
        }
        cx.notify();
    }

    fn show_from_top(&mut self, cx: &mut Context<Self>) {
        self.selected = self.peeked(cx).map(|thread| thread.thread_id.clone());
        self.last_index = 0;
        self.scroll.set_offset(point(px(0.0), px(0.0)));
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

    fn set_has_pull_request(&mut self, has_pull_request: bool, cx: &mut Context<Self>) {
        self.has_pull_request = has_pull_request;
        self.show_from_top(cx);
    }

    fn load_order(&mut self, cx: &Context<Self>) {
        let runtime = self.state.read(cx).runtime.clone();
        let saved = cx.background_spawn(async move { runtime.settings().sidebar_inbox_prefs() });
        self.load_order = Some(cx.spawn(async move |this, cx| {
            let Ok((_, order, ..)) = saved.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let order = ThreadOrder::from_key(order);
                if this.order != order {
                    this.order = order;
                    this.rebuild(cx);
                }
            });
        }));
    }

    fn set_order(&mut self, order: ThreadOrder, cx: &mut Context<Self>) {
        self.load_order = None;
        self.order = order;
        self.show_from_top(cx);
        self.state.update(cx, |state, cx| {
            state.set_inbox_display_option(None, Some(order.key()), None, None, cx);
        });
    }

    fn show_board(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.board.shown != shown {
            self.board.shown = shown;
            self.focus_list = true;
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

    fn selected_index(&self) -> Option<usize> {
        self.table.index_of(self.selected.as_deref()?)
    }

    fn toggle_done(&mut self, thread_id: &str, cx: &mut Context<Self>) {
        toggle_done(&self.state, thread_id, cx);
        self.focus_list = true;
        cx.notify();
    }

    fn open_item(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(index) = self.table.index_of(key) else {
            return;
        };
        self.selected = Some(key.to_owned());
        match &self.table.items[index] {
            Item::Thread(thread) => {
                open_in_agent(&self.state, &self.table.threads[*thread].row.thread, cx);
            }
            Item::Subagent {
                thread,
                details,
                line,
            } => {
                let thread = &self.table.threads[*thread].row.thread;
                self.open_subagent(
                    &thread.project_id,
                    &thread.thread_id,
                    &details.subagents[*line],
                    cx,
                );
            }
        }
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

    fn set_visible(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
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

    fn search_focused(&self, window: &Window, cx: &Context<Self>) -> bool {
        self.search.focus_handle(cx).is_focused(window)
    }
}
