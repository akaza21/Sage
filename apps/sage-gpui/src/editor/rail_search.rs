use std::time::Duration;

use gpui::{
    App, Context, Entity, Global, KeyBinding, Subscription, Task, UniformListScrollHandle, Window,
    actions, prelude::*,
};
use gpui_component::input::{InputEvent, InputState};
use sage_workspace::search::SearchControl;

use crate::runtime::{MAX_SEARCH_MATCHES, SearchHit};
use crate::shell::platform_chord;
use crate::state::WorkbenchState;

use super::rail::EditorRail;
use super::rail_search_filters::SearchFilters;
use super::rail_search_model::SearchQueryOptions;
use super::rail_search_replace::ReplaceState;
use super::rail_search_results::{ResultScope, SearchResults};

/// Typing pause before a search-as-you-type run starts.
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(150);
/// How often the live match count repaints while a search runs.
const PROGRESS_TICK: Duration = Duration::from_millis(100);

actions!(sage_search, [SearchInFiles, ReplaceAllResults]);

pub(super) const SEARCH_KEY_CONTEXT: &str = "EditorSearch";

struct SearchKeybindingsRegistered;

impl Global for SearchKeybindingsRegistered {}

fn ensure_search_keybindings(cx: &mut App) {
    if cx.has_global::<SearchKeybindingsRegistered>() {
        return;
    }
    cx.set_global(SearchKeybindingsRegistered);
    cx.bind_keys([
        KeyBinding::new(
            platform_chord("cmd-shift-f", "ctrl-shift-f"),
            SearchInFiles,
            Some("Workbench"),
        ),
        KeyBinding::new(
            platform_chord("cmd-alt-enter", "ctrl-alt-enter"),
            ReplaceAllResults,
            Some(SEARCH_KEY_CONTEXT),
        ),
    ]);
}

type Cx<'a> = Context<'a, EditorRail>;
type State = Entity<WorkbenchState>;

pub(super) struct SearchState {
    pub(super) search_input: Entity<InputState>,
    pub(super) filters: SearchFilters,
    /// Match Case, Match Whole Word, Use Regular Expression.
    pub(super) flags: [bool; 3],
    pub(super) active_query: Option<SearchQueryOptions>,
    pub(super) results: SearchResults,
    pub(super) selected: Option<ResultScope>,
    pub(super) scroll: UniformListScrollHandle,
    pub(super) replace: ReplaceState,
    pub(super) truncated: bool,
    pub(super) capped: bool,
    pub(super) ran: bool,
    pub(super) loading: bool,
    pub(super) error: Option<String>,
    pub(super) seq: u64,
    pub(super) control: SearchControl,
    search_task: Option<Task<()>>,
    progress_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl SearchState {
    pub(super) fn new(window: &mut Window, cx: &mut Cx) -> Self {
        ensure_search_keybindings(cx);
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let filters = SearchFilters::new(window, cx);
        let inputs = [
            &search_input,
            &filters.include_input,
            &filters.exclude_input,
        ];
        let replace = ReplaceState::new(window, cx);
        let replace_sub = cx.subscribe(&replace.input, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.search.refresh_preview(cx);
            }
        });
        let subs = inputs.map(|input| {
            cx.subscribe_in(input, window, |this, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::PressEnter { .. } => this.search.run_search(&this.state, cx),
                InputEvent::Change => this.search.schedule_search(&this.state, cx),
                _ => {}
            })
        });
        Self {
            search_input,
            filters,
            flags: [false; 3],
            active_query: None,
            results: SearchResults::default(),
            selected: None,
            scroll: UniformListScrollHandle::new(),
            replace,
            truncated: false,
            capped: false,
            ran: false,
            loading: false,
            error: None,
            seq: 0,
            control: SearchControl::default(),
            search_task: None,
            progress_task: None,
            _subs: subs.into_iter().chain([replace_sub]).collect(),
        }
    }

    pub(super) fn focus_input(&self, window: &mut Window, cx: &mut Cx) {
        self.search_input
            .update(cx, |inp, cx| inp.focus(window, cx));
    }

    /// Cancels the running or pending search so its result can never land.
    fn supersede(&mut self) -> u64 {
        self.control.cancel();
        self.search_task = None;
        self.progress_task = None;
        self.replace.clear_question();
        self.seq = self.seq.wrapping_add(1);
        self.seq
    }

    pub(super) fn clear(&mut self) {
        self.supersede();
        self.active_query = None;
        self.set_results(Vec::new(), [false, false], None);
        (self.ran, self.loading) = (false, false);
    }

    fn set_results(&mut self, hits: Vec<SearchHit>, flags: [bool; 2], err: Option<String>) {
        self.results = SearchResults::new(hits);
        self.selected = None;
        [self.truncated, self.capped] = flags;
        self.error = err;
    }

    pub(super) fn is_searching(&self) -> bool {
        self.search_task.is_some()
    }

    fn query(&self, cx: &Cx) -> String {
        self.search_input.read(cx).value().trim().to_owned()
    }

    /// Search-as-you-type: runs after a short pause, cancelling the superseded search now.
    fn schedule_search(&mut self, state: &State, cx: &mut Cx) {
        if self.query(cx).is_empty() {
            self.clear();
            return cx.notify();
        }
        let (seq, state) = (self.supersede(), state.clone());
        self.search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            let _ = this.update(cx, |rail, cx| {
                if rail.search.seq == seq {
                    rail.search.run_search(&state, cx);
                }
            });
        }));
    }

    pub(super) fn rerun_if_ran(&mut self, state: &State, cx: &mut Cx) {
        if self.ran {
            return self.run_search(state, cx);
        }
        cx.notify();
    }

    pub(super) fn run_search(&mut self, state: &State, cx: &mut Cx) {
        let query = self.query(cx);
        let st = state.read(cx);
        let runtime = st.runtime.clone();
        let pid = st.active_project.as_ref().map(|p| p.id.clone());
        let Some(pid) = pid.filter(|_| !query.is_empty()) else {
            self.clear();
            return cx.notify();
        };
        let options = self.filters.options(self.flags, cx);
        let [case_sensitive, whole_word, use_regex] = self.flags;
        let captured_query = SearchQueryOptions {
            query: query.clone(),
            case_sensitive,
            whole_word,
            use_regex,
        };
        let req_seq = self.supersede();
        let control = SearchControl::default();
        self.control = control.clone();
        (self.ran, self.loading, self.error) = (true, true, None);
        self.progress_task = Some(cx.spawn(async move |this, cx| {
            while this.update(cx, |_, cx| cx.notify()).is_ok() {
                cx.background_executor().timer(PROGRESS_TICK).await;
            }
        }));
        self.search_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    runtime
                        .search_workspace(&pid, &query, &options, &control)
                        .map_err(|err| err.to_string())
                })
                .await;
            let _ = this.update(cx, |rail, cx| {
                let search = &mut rail.search;
                if search.seq != req_seq {
                    return;
                }
                (search.loading, search.search_task, search.progress_task) = (false, None, None);
                match result {
                    Ok((hits, truncated)) => {
                        let capped =
                            truncated && search.control.matches_found() >= MAX_SEARCH_MATCHES;
                        search.set_results(hits, [truncated, capped], None);
                        search.active_query = Some(captured_query);
                        search.refresh_preview(cx);
                    }
                    Err(err) => {
                        search.active_query = None;
                        search.set_results(Vec::new(), [false, false], Some(err));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl EditorRail {
    pub(super) fn toggle_search_mode(&mut self, index: usize, cx: &mut Cx<'_>) {
        self.search.flags[index] = !self.search.flags[index];
        self.search.rerun_if_ran(&self.state, cx);
    }
}
