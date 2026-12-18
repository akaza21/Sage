//! Async bounded multi-root workspace search panel with Case / Whole-Word / Regex toggles,
//! VS Code-style include/exclude details, a debounced search-as-you-type that cancels the
//! superseded search, a live `Searching… N matches` count, and filename-first file groups.

use std::collections::HashSet;
use std::time::Duration;

use gpui::{
    AnyElement, Context, Entity, FontWeight, Subscription, Task, Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, IconName, Selectable as _, Sizable as _, h_flex, v_flex};
use sage_workspace::search::SearchControl;

use crate::runtime::{MAX_SEARCH_MATCHES, SearchHit};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::rail::EditorRail;
use super::rail_search_filters::{SearchFilters, input_shell, status_label};
use super::rail_search_model::{SearchFileGroup, SearchQueryOptions, group_search_hits};
use super::rail_search_rows::{render_file_group_header, render_match_row};
use crate::ui::{Labeled as _, ghost_icon_button};

/// Typing pause before a search-as-you-type run starts.
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(150);
/// How often the live match count repaints while a search runs.
const PROGRESS_TICK: Duration = Duration::from_millis(100);

type Cx<'a> = Context<'a, EditorRail>;
type State = Entity<WorkbenchState>;

pub(super) struct SearchState {
    pub(super) search_input: Entity<InputState>,
    pub(super) filters: SearchFilters,
    /// Match Case, Match Whole Word, Use Regular Expression.
    flags: [bool; 3],
    active_query: Option<SearchQueryOptions>,
    hit_count: usize,
    groups: Vec<SearchFileGroup>,
    collapsed_files: HashSet<String>,
    truncated: bool,
    capped: bool,
    ran: bool,
    loading: bool,
    error: Option<String>,
    seq: u64,
    control: SearchControl,
    search_task: Option<Task<()>>,
    progress_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl SearchState {
    pub(super) fn new(window: &mut Window, cx: &mut Cx) -> Self {
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search workspace…"));
        let filters = SearchFilters::new(window, cx);
        let inputs = [
            &search_input,
            &filters.include_input,
            &filters.exclude_input,
        ];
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
            hit_count: 0,
            groups: Vec::new(),
            collapsed_files: HashSet::new(),
            truncated: false,
            capped: false,
            ran: false,
            loading: false,
            error: None,
            seq: 0,
            control: SearchControl::default(),
            search_task: None,
            progress_task: None,
            _subs: subs.into(),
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
        self.seq = self.seq.wrapping_add(1);
        self.seq
    }

    pub(super) fn clear(&mut self) {
        self.supersede();
        self.active_query = None;
        self.set_results(Vec::new(), [false, false], None);
        self.collapsed_files.clear();
        (self.ran, self.loading) = (false, false);
    }

    fn set_results(&mut self, hits: Vec<SearchHit>, flags: [bool; 2], err: Option<String>) {
        self.hit_count = hits.len();
        self.groups = group_search_hits(&hits);
        [self.truncated, self.capped] = flags;
        self.error = err;
    }

    pub(super) fn toggle_file_collapsed(&mut self, key: String, cx: &mut Cx) {
        if !self.collapsed_files.remove(&key) {
            self.collapsed_files.insert(key);
        }
        cx.notify();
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
        self.collapsed_files.clear();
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

    pub(super) fn render(&self, palette: SagePalette, cx: &mut Cx) -> AnyElement {
        let mono = cx.theme().mono_font_family.clone();
        let status = status_label(
            self.loading.then(|| self.control.matches_found()),
            self.error.as_deref(),
            self.ran,
            [self.hit_count, self.groups.len()],
            [self.truncated, self.capped],
        );
        let status_color = if self.error.is_some() {
            palette.danger
        } else if self.truncated && !self.loading {
            palette.warning
        } else {
            palette.text_muted
        };

        let mut rows: Vec<AnyElement> = Vec::new();
        let mut hit_idx = 0usize;
        for (group_idx, group) in self.groups.iter().enumerate() {
            let collapsed = self.collapsed_files.contains(&group.key);
            rows.push(render_file_group_header(
                group_idx, group, collapsed, palette, cx,
            ));
            if !collapsed {
                for hit in &group.matches {
                    rows.push(render_match_row(
                        hit_idx,
                        hit,
                        self.active_query.as_ref(),
                        &mono,
                        palette,
                        cx,
                    ));
                    hit_idx += 1;
                }
            }
        }

        let toggles = [
            ("srch-case", "Aa", "Match Case"),
            ("srch-word", "ab", "Match Whole Word"),
            ("srch-re", ".*", "Use Regular Expression"),
        ];
        let toggles = toggles
            .into_iter()
            .enumerate()
            .map(|(idx, (id, text, label))| {
                let on = self.flags[idx];
                let btn = Button::new(id)
                    .xsmall()
                    .compact()
                    .label(text)
                    .labeled(label)
                    .toggled(on);
                if on { btn.primary() } else { btn.ghost() }.on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.search.flags[idx] = !this.search.flags[idx];
                        this.search.rerun_if_ran(&this.state, cx);
                    },
                ))
            });
        let details_open = self.filters.details_open;
        let details_btn =
            ghost_icon_button("srch-details", IconName::Ellipsis, "Toggle Search Details")
                .selected(details_open)
                .toggled(details_open)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.search.filters.details_open = !this.search.filters.details_open;
                    cx.notify();
                }));

        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                h_flex()
                    .h(px(44.0))
                    .px_3()
                    .items_center()
                    .border_b_1()
                    .border_color(palette.hairline)
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_muted)
                            .child("SEARCH"),
                    ),
            )
            .child(
                v_flex()
                    .p_2()
                    .gap_1p5()
                    .border_b_1()
                    .border_color(palette.hairline)
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(input_shell(
                                &self.search_input,
                                Some(IconName::Search),
                                [34.0, 13.0],
                                palette,
                            ))
                            .child(
                                Button::new("rail-search-go")
                                    .labeled("Search")
                                    .small()
                                    .primary()
                                    .icon(IconName::Search)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.search.run_search(&this.state, cx)
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .children(toggles)
                            .child(div().flex_1())
                            .child(details_btn),
                    )
                    .when(details_open, |el| {
                        el.child(self.filters.render_details(palette, cx))
                    }),
            )
            .child(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(status_color)
                    .child(status),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .pb_2()
                    .when(self.loading, |this| this.opacity(0.45))
                    .children(rows)
                    .overflow_y_scrollbar()
                    .id("rail-search-scroll"),
            )
            .into_any_element()
    }
}
