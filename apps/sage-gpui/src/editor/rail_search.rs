//! Async bounded multi-root workspace search panel with Case / Whole-Word / Regex toggles.

use gpui::{AnyElement, Context, Entity, FontWeight, Task, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};

use crate::runtime::{MAX_SEARCH_MATCHES, SearchHit};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::rail::{EditorRail, EditorRailEvent, active_tab_resource};

pub(super) struct SearchState {
    pub(super) search_input: Entity<InputState>,
    case_sensitive: bool,
    whole_word: bool,
    use_regex: bool,
    hits: Vec<SearchHit>,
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
            hits: Vec::new(),
            truncated: false,
            ran: false,
            loading: false,
            error: None,
            seq: 0,
            search_task: None,
        }
    }

    pub(super) fn clear(&mut self) {
        self.hits.clear();
        self.truncated = false;
        self.ran = false;
        self.loading = false;
        self.error = None;
        self.search_task = None;
        self.seq = self.seq.wrapping_add(1);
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
        self.seq = self.seq.wrapping_add(1);
        let req_seq = self.seq;
        self.ran = true;
        self.loading = true;
        self.error = None;
        self.truncated = false;
        self.search_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    runtime
                        .search_workspace_with_options(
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
                    Ok(mut hits) => {
                        let truncated = hits.len() >= MAX_SEARCH_MATCHES;
                        hits.truncate(MAX_SEARCH_MATCHES);
                        rail.search.hits = hits;
                        rail.search.truncated = truncated;
                        rail.search.error = None;
                    }
                    Err(err) => {
                        rail.search.hits.clear();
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
        let status_label = if self.loading {
            "Searching workspace…".to_owned()
        } else if let Some(err) = &self.error {
            err.clone()
        } else if self.ran {
            if self.truncated {
                format!(
                    "{}+ matches (capped at {MAX_SEARCH_MATCHES})",
                    self.hits.len()
                )
            } else {
                format!("{} matches", self.hits.len())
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

        let items = self.hits.iter().enumerate().map(|(idx, hit)| {
            let res = hit.resource.clone();
            let line = hit.line_number;
            v_flex()
                .id(("search-hit", idx))
                .px_3()
                .py_1p5()
                .gap_0p5()
                .border_b_1()
                .border_color(palette.hairline)
                .cursor_pointer()
                .hover(move |s| s.bg(palette.row_hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let r = res.clone();
                    let activated = this.state.update(cx, |st, cx| {
                        st.open_file_tab(r.clone(), cx);
                        active_tab_resource(st).as_ref() == Some(&r)
                    });
                    if activated {
                        cx.emit(EditorRailEvent::JumpToLine(line));
                    }
                }))
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.accent_text)
                        .truncate()
                        .child(format!(
                            "{}:{}",
                            hit.resource.relative_path, hit.line_number
                        )),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .truncate()
                        .child(hit.preview.clone()),
                )
        });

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
                    .children(items)
                    .when(self.truncated, |this| {
                        this.child(
                            div()
                                .px_3()
                                .py_2()
                                .text_xs()
                                .text_color(palette.warning)
                                .child(format!(
                                    "Results truncated at {MAX_SEARCH_MATCHES} matches."
                                )),
                        )
                    })
                    .overflow_y_scrollbar()
                    .id("rail-search-scroll"),
            )
            .into_any_element()
    }
}
