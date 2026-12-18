//! Async bounded multi-root workspace search panel with Case / Whole-Word / Regex toggles,
//! collapsible filename-first file groups, right-aligned line numbers, and match highlights.

use std::collections::HashSet;

use gpui::{AnyElement, Context, Entity, FontWeight, Task, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};

use crate::runtime::{MAX_SEARCH_MATCHES, SearchHit};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::rail::EditorRail;
use super::rail_search_model::{SearchFileGroup, SearchQueryOptions, group_search_hits};
use super::rail_search_rows::{render_file_group_header, render_match_row};
use crate::ui::Labeled as _;

pub(super) struct SearchState {
    pub(super) search_input: Entity<InputState>,
    case_sensitive: bool,
    whole_word: bool,
    use_regex: bool,
    active_query: Option<SearchQueryOptions>,
    hits: Vec<SearchHit>,
    groups: Vec<SearchFileGroup>,
    collapsed_files: HashSet<String>,
    truncated: bool,
    ran: bool,
    loading: bool,
    error: Option<String>,
    seq: u64,
    search_task: Option<Task<()>>,
}

impl SearchState {
    pub(super) fn new(window: &mut Window, cx: &mut Context<EditorRail>) -> Self {
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search workspace…"));
        Self {
            search_input,
            case_sensitive: false,
            whole_word: false,
            use_regex: false,
            active_query: None,
            hits: Vec::new(),
            groups: Vec::new(),
            collapsed_files: HashSet::new(),
            truncated: false,
            ran: false,
            loading: false,
            error: None,
            seq: 0,
            search_task: None,
        }
    }

    pub(super) fn focus_input(&self, window: &mut Window, cx: &mut Context<EditorRail>) {
        self.search_input
            .update(cx, |inp, cx| inp.focus(window, cx));
    }

    pub(super) fn clear(&mut self) {
        self.active_query = None;
        self.hits.clear();
        self.groups.clear();
        self.collapsed_files.clear();
        self.truncated = false;
        self.ran = false;
        self.loading = false;
        self.error = None;
        self.search_task = None;
        self.seq = self.seq.wrapping_add(1);
    }

    pub(super) fn toggle_file_collapsed(&mut self, key: String, cx: &mut Context<EditorRail>) {
        if !self.collapsed_files.remove(&key) {
            self.collapsed_files.insert(key);
        }
        cx.notify();
    }

    pub(super) fn run_search(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<EditorRail>,
    ) {
        let query = self.search_input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            self.clear();
            cx.notify();
            return;
        }
        let (pid, runtime) = {
            let st = state.read(cx);
            (
                st.active_project.as_ref().map(|p| p.id.clone()),
                st.runtime.clone(),
            )
        };
        let Some(pid) = pid else {
            self.clear();
            cx.notify();
            return;
        };
        let (case_sensitive, whole_word, use_regex) =
            (self.case_sensitive, self.whole_word, self.use_regex);
        let captured_query = SearchQueryOptions {
            query: query.clone(),
            case_sensitive,
            whole_word,
            use_regex,
        };
        self.seq = self.seq.wrapping_add(1);
        let req_seq = self.seq;
        self.ran = true;
        self.loading = true;
        self.error = None;
        self.truncated = false;
        self.collapsed_files.clear();
        self.search_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    runtime
                        .search_workspace_with_options_bounded(
                            &pid,
                            &query,
                            case_sensitive,
                            whole_word,
                            use_regex,
                        )
                        .map_err(|err| err.to_string())
                })
                .await;
            let _ = this.update(cx, |rail, cx| {
                if rail.search.seq != req_seq {
                    return;
                }
                rail.search.loading = false;
                rail.search.search_task = None;
                match result {
                    Ok((mut hits, engine_truncated)) => {
                        let truncated = engine_truncated || hits.len() >= MAX_SEARCH_MATCHES;
                        hits.truncate(MAX_SEARCH_MATCHES);
                        rail.search.groups = group_search_hits(&hits);
                        rail.search.hits = hits;
                        rail.search.active_query = Some(captured_query);
                        rail.search.truncated = truncated;
                        rail.search.error = None;
                    }
                    Err(err) => {
                        rail.search.active_query = None;
                        rail.search.hits.clear();
                        rail.search.groups.clear();
                        rail.search.truncated = false;
                        rail.search.error = Some(err);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn toggle_option(
        &mut self,
        state: &Entity<WorkbenchState>,
        which: u8,
        cx: &mut Context<EditorRail>,
    ) {
        match which {
            0 => self.case_sensitive = !self.case_sensitive,
            1 => self.whole_word = !self.whole_word,
            _ => self.use_regex = !self.use_regex,
        }
        if self.ran {
            self.run_search(state, cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn render(&self, palette: SagePalette, cx: &mut Context<EditorRail>) -> AnyElement {
        let mono = cx.theme().mono_font_family.clone();
        let file_count = self.groups.len();
        let status_label = if self.loading {
            "Searching…".to_owned()
        } else if let Some(err) = &self.error {
            err.clone()
        } else if self.ran {
            let file_noun = if file_count == 1 { "file" } else { "files" };
            let match_noun = if self.hits.len() == 1 {
                "match"
            } else {
                "matches"
            };
            if self.truncated {
                let note = if self.hits.len() >= MAX_SEARCH_MATCHES {
                    format!("capped at {MAX_SEARCH_MATCHES}")
                } else {
                    "partial".to_owned()
                };
                format!(
                    "{}+ {match_noun} in {file_count} {file_noun} ({note})",
                    self.hits.len()
                )
            } else if self.hits.is_empty() {
                "No matches found".to_owned()
            } else {
                format!(
                    "{} {match_noun} in {file_count} {file_noun}",
                    self.hits.len()
                )
            }
        } else {
            "Search files across all roots (.gitignore respected)".to_owned()
        };
        let status_color = if self.error.is_some() {
            palette.danger
        } else if self.truncated {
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

        let toggle_btn =
            |id: &'static str, lbl: &'static str, tip: &'static str, on: bool, idx: u8| {
                let btn = Button::new(id)
                    .xsmall()
                    .compact()
                    .label(lbl)
                    .tooltip(tip)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.search.toggle_option(&this.state, idx, cx);
                    }));
                if on { btn.primary() } else { btn.ghost() }
            };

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
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(34.0))
                                    .px(px(10.0))
                                    .gap(px(8.0))
                                    .items_center()
                                    .rounded(px(8.0))
                                    .bg(palette.composer)
                                    .border_1()
                                    .border_color(palette.hairline_strong)
                                    .child(
                                        Icon::new(IconName::Search)
                                            .size(px(14.0))
                                            .flex_shrink_0()
                                            .text_color(palette.text_muted),
                                    )
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            Input::new(&self.search_input)
                                                .small()
                                                .appearance(false)
                                                .bordered(false)
                                                .cleanable(true)
                                                .text_size(px(13.0))
                                                .p_0(),
                                        ),
                                    ),
                            )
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
                            .child(toggle_btn(
                                "srch-case",
                                "Aa",
                                "Match Case",
                                self.case_sensitive,
                                0,
                            ))
                            .child(toggle_btn(
                                "srch-word",
                                "ab",
                                "Match Whole Word",
                                self.whole_word,
                                1,
                            ))
                            .child(toggle_btn(
                                "srch-re",
                                ".*",
                                "Use Regular Expression",
                                self.use_regex,
                                2,
                            )),
                    ),
            )
            .child(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(status_color)
                    .child(status_label),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .pb_2()
                    .when(self.loading, |this| this.opacity(0.45))
                    .children(rows)
                    .when(self.truncated, |this| {
                        this.child(
                            div()
                                .px_3()
                                .py_2()
                                .text_xs()
                                .text_color(palette.warning)
                                .child(if self.hits.len() >= MAX_SEARCH_MATCHES {
                                    format!("Results truncated at {MAX_SEARCH_MATCHES} matches.")
                                } else {
                                    "Search stopped early at scan limit.".to_owned()
                                }),
                        )
                    })
                    .overflow_y_scrollbar()
                    .id("rail-search-scroll"),
            )
            .into_any_element()
    }
}
