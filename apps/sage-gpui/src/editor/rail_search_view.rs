use gpui::{AnyElement, Context, Window, div, prelude::*, px, uniform_list};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Disableable as _, Selectable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use crate::theme::SagePalette;

use super::code_tab_find_view::{MODES, field, find_button, mode_button};
use super::rail::EditorRail;
use super::rail_rows::side_bar_title;
use super::rail_search::SearchState;
use super::rail_search_filters::status_label;
use super::rail_search_results::ResultScope;

const WIDTH_WITHOUT_TEXT_BEFORE_MATCH: f32 = 150.0;
const CHAR_WIDTH: f32 = 6.0;

type Cx<'a> = Context<'a, EditorRail>;

impl SearchState {
    pub(super) fn render(
        &self,
        width: f32,
        palette: SagePalette,
        window: &Window,
        cx: &mut Cx,
    ) -> AnyElement {
        let before_match = ((width - WIDTH_WITHOUT_TEXT_BEFORE_MATCH) / CHAR_WIDTH) as usize;
        let details_open = self.filters.details_open;
        let count = self.results.count(&ResultScope::All);
        let status = status_label(
            self.loading.then(|| self.control.matches_found()),
            self.error.as_deref(),
            self.ran,
            count,
            [self.truncated, self.capped],
        );
        let status_color = if self.error.is_some() {
            palette.danger
        } else if self.truncated && !self.loading {
            palette.warning
        } else {
            palette.text_secondary
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .child(self.render_header(cx))
            .child(self.render_fields(palette, window, cx))
            .when(details_open, |panel| {
                panel.child(self.filters.render_details(palette, window, cx))
            })
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(20.0))
                    .py(px(6.0))
                    .text_size(px(13.0))
                    .text_color(status_color)
                    .children(status),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .when(self.loading, |list| list.opacity(0.45))
                    .child(
                        uniform_list(
                            "rail-search-rows",
                            self.results.rows.len(),
                            cx.processor(move |rail, range: std::ops::Range<usize>, _, cx| {
                                let search = &rail.search;
                                range
                                    .filter_map(|index| search.results.rows.get(index).copied())
                                    .filter_map(|row| {
                                        search.render_row(row, before_match, palette, cx)
                                    })
                                    .map(|row| div().w_full().px(px(6.0)).child(row))
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(&self.scroll)
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.scroll),
            )
            .into_any_element()
    }

    fn render_header(&self, cx: &mut Cx) -> impl IntoElement + use<> {
        let id = cx.entity_id();
        let none = self.results.rows.is_empty();
        let buttons = h_flex()
            .gap(px(4.0))
            .child(
                find_button("search-refresh", id, IconName::RefreshCw, "Refresh")
                    .disabled(!self.ran)
                    .on_click(
                        cx.listener(|rail, _, _, cx| rail.search.run_search(&rail.state, cx)),
                    ),
            )
            .child(
                find_button("search-clear", id, IconName::Eraser, "Clear Search Results")
                    .disabled(!self.ran)
                    .on_click(cx.listener(|rail, _, window, cx| {
                        rail.search
                            .search_input
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        rail.search.clear();
                        rail.search.focus_input(window, cx);
                        cx.notify();
                    })),
            )
            .child(
                find_button(
                    "search-collapse",
                    id,
                    IconName::ChevronsDownUp,
                    "Collapse All",
                )
                .disabled(none)
                .on_click(cx.listener(|rail, _, _, cx| {
                    rail.search.results.collapse_all();
                    cx.notify();
                })),
            );
        side_bar_title("Search").child(buttons)
    }

    fn render_fields(
        &self,
        palette: SagePalette,
        window: &Window,
        cx: &mut Cx,
    ) -> impl IntoElement + use<> {
        let id = cx.entity_id();
        let details_open = self.filters.details_open;
        let names = ["search-case", "search-word", "search-regex"];
        let modes =
            names
                .into_iter()
                .zip(MODES)
                .enumerate()
                .map(|(index, (name, (_, icon, label)))| {
                    mode_button(name, id, icon, label, self.flags[index], palette).on_click(
                        cx.listener(move |rail, _, _, cx| rail.toggle_search_mode(index, cx)),
                    )
                });
        let query = field(
            &self.search_input,
            self.error.is_some(),
            palette,
            window,
            cx,
        )
        .children(modes);
        h_flex()
            .flex_shrink_0()
            .items_stretch()
            .pl(px(4.0))
            .pr(px(10.0))
            .gap(px(2.0))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.0))
                    .child(h_flex().child(query))
                    .child(
                        h_flex().justify_end().child(
                            find_button(
                                "search-details",
                                id,
                                IconName::Ellipsis,
                                "Toggle Search Details",
                            )
                            .h(px(16.0))
                            .selected(details_open)
                            .toggled(details_open)
                            .on_click(cx.listener(|rail, _, _, cx| {
                                rail.search.filters.details_open =
                                    !rail.search.filters.details_open;
                                cx.notify();
                            })),
                        ),
                    ),
            )
    }
}
