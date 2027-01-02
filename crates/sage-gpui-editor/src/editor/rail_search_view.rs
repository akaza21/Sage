use gpui::{AnyElement, Context, Div, Window, div, prelude::*, px, uniform_list};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Disableable as _, Icon, Selectable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use sage_gpui_core::loading::{SpinnerSize, render_spinner};
use sage_gpui_core::shell_shared::keybindings::with_keys;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{ButtonTone, Dialog, dialog_over_window, ghost_icon_button, text_button};

use super::code_tab_find_view::{MODES, field, find_button, mode_button};
use super::code_tab_keys::ReplaceAllInFile;
use super::rail::EditorRail;
use super::rail_rows::side_bar_title;
use super::rail_search::{SEARCH_KEY_CONTEXT, SearchState};
use super::rail_search_filters::status_label;
use super::rail_search_results::ResultScope;

const WIDTH_WITHOUT_TEXT_BEFORE_MATCH: f32 = 150.0;
const CHAR_WIDTH: f32 = 6.0;

type Cx<'a> = Context<'a, EditorRail>;

impl SearchState {
    pub(super) fn render(
        &self,
        width: f32,
        project_id: Option<&str>,
        palette: SagePalette,
        window: &mut Window,
        cx: &mut Cx,
    ) -> AnyElement {
        let before_match = if self.replace.open {
            0
        } else {
            ((width - WIDTH_WITHOUT_TEXT_BEFORE_MATCH) / f32::from(ui_px(CHAR_WIDTH))) as usize
        };
        let details_open = self.filters.details_open;
        let count = self.results.count(&ResultScope::All);
        let status = status_label(
            self.loading.then(|| self.control.matches_found()),
            self.error.as_deref(),
            self.ran,
            count,
            self.truncated,
            self.limit_reason,
        );
        let status_color = if self.error.is_some() {
            palette.danger
        } else if self.truncated && !self.loading {
            palette.warning
        } else {
            palette.text_secondary
        };
        v_flex()
            .key_context(SEARCH_KEY_CONTEXT)
            .flex_1()
            .min_h_0()
            .on_action(cx.listener(|rail, _: &ReplaceAllInFile, window, cx| {
                rail.ask_to_replace(ResultScope::All, window, cx);
            }))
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
                    .text_size(ui_px(13.0))
                    .text_color(status_color)
                    .child(
                        h_flex()
                            .gap(px(6.0))
                            .when(self.loading, |line| {
                                let color = palette.text_secondary;
                                line.child(render_spinner(
                                    "search-loading",
                                    SpinnerSize::Xs,
                                    color,
                                    true,
                                ))
                            })
                            .children(status.map(|status| div().min_w_0().child(status))),
                    ),
            )
            .children(self.render_last_replace(project_id, palette, cx))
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
                                    .filter_map(|(depth, row)| {
                                        search.render_row(row, depth, before_match, palette, cx)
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
            .children(self.render_question(palette, window, cx))
            .into_any_element()
    }

    fn render_header(&self, cx: &mut Cx) -> impl IntoElement + use<> {
        let id = cx.entity_id();
        let none = self.results.rows.is_empty();
        let (view_icon, view_label) = if self.results.as_tree {
            (IconName::List, "View as List")
        } else {
            (IconName::ListTree, "View as Tree")
        };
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
                        for input in [&rail.search.search_input, &rail.search.replace.input] {
                            input.update(cx, |input, cx| input.set_value("", window, cx));
                        }
                        rail.search.clear_results();
                        rail.search.focus_input(window, cx);
                        cx.notify();
                    })),
            )
            .child(
                find_button("search-view", id, view_icon, view_label)
                    .disabled(none)
                    .on_click(cx.listener(|rail, _, _, cx| {
                        rail.search.results.toggle_tree();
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
        let chevron = if self.replace.open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        h_flex()
            .flex_shrink_0()
            .items_stretch()
            .pl(px(4.0))
            .pr(px(10.0))
            .gap(px(2.0))
            .child(
                find_button("search-toggle-replace", id, chevron, "Toggle Replace")
                    .toggled(self.replace.open)
                    .w(px(18.0))
                    .h(px(if self.replace.open { 55.0 } else { 26.0 }))
                    .on_click(cx.listener(|rail, _, window, cx| {
                        rail.search.toggle_replace(window, cx);
                    })),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.0))
                    .child(h_flex().child(query))
                    .when(self.replace.open, |fields| {
                        fields.child(self.render_replace_row(palette, window, cx))
                    })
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

    fn render_replace_row(&self, palette: SagePalette, window: &Window, cx: &mut Cx) -> Div {
        let action = if self.replace.is_replacing() {
            find_button(
                "search-replace-cancel-run",
                cx.entity_id(),
                IconName::Close,
                "Cancel replace",
            )
            .on_click(cx.listener(|rail, _, _, cx| {
                rail.cancel_replace(cx);
            }))
        } else {
            find_button(
                "search-replace-all",
                cx.entity_id(),
                IconName::ReplaceAll,
                with_keys("Replace all", &ReplaceAllInFile, cx),
            )
            .disabled(!self.can_replace())
            .on_click(cx.listener(|rail, _, window, cx| {
                rail.ask_to_replace(ResultScope::All, window, cx);
            }))
        };
        h_flex()
            .gap(px(3.0))
            .child(field(&self.replace.input, false, palette, window, cx))
            .child(action)
    }

    fn render_last_replace(
        &self,
        project_id: Option<&str>,
        palette: SagePalette,
        cx: &mut Cx,
    ) -> Option<AnyElement> {
        let last = self.replace.last_for(project_id)?;
        let dismiss_pid = last.project_id.clone();
        Some(
            v_flex()
                .id("search-last-replace")
                .debug_selector(|| "search-last-replace".to_owned())
                .flex_shrink_0()
                .max_h(px(160.0))
                .overflow_y_scroll()
                .mx(px(8.0))
                .mb(px(6.0))
                .p(px(6.0))
                .pl(px(10.0))
                .rounded(px(6.0))
                .bg(palette.fill_soft)
                .text_size(ui_px(12.0))
                .child(
                    h_flex()
                        .gap(px(4.0))
                        .child(div().flex_1().min_w_0().child(last.message.clone()))
                        .when(
                            !last.undo.is_empty() && self.replace.task.is_none(),
                            |row| {
                                row.child(
                                    text_button("search-undo-replace", "Undo", &palette)
                                        .debug_selector(|| "search-undo-replace".to_owned())
                                        .tab_index(0)
                                        .focus_visible(move |button| {
                                            button.bg(palette.row_selected)
                                        })
                                        .on_click(
                                            cx.listener(|rail, _, _, cx| rail.undo_replace(cx)),
                                        ),
                                )
                            },
                        )
                        .child(
                            ghost_icon_button("search-last-close", IconName::Close, "Dismiss")
                                .on_click(cx.listener(move |rail, _, _, cx| {
                                    rail.search.replace.take_last_for(&dismiss_pid);
                                    cx.notify();
                                })),
                        ),
                )
                .children(last.skipped.iter().map(|(resource, reason)| {
                    let name = format!("search-skipped-{}", resource.relative_path);
                    let reason = reason.trim_end_matches('.');
                    div()
                        .debug_selector(move || name)
                        .text_color(palette.warning)
                        .child(format!("Skipped {}: {reason}.", resource.relative_path))
                }))
                .into_any_element(),
        )
    }

    fn render_question(
        &self,
        palette: SagePalette,
        window: &mut Window,
        cx: &mut Cx,
    ) -> Option<AnyElement> {
        let question = self.replace.question.as_ref()?;
        let answer = |replace: bool, cx: &mut Cx| {
            let rail = cx.weak_entity();
            move |window: &mut Window, cx: &mut gpui::App| {
                let _ = rail.update(cx, |rail, cx| rail.answer_question(replace, window, cx));
            }
        };
        let dialog = Dialog {
            id: "search-replace-question",
            title: question.title.clone().into(),
            detail: question.detail.clone().into(),
            icon: Icon::new(IconName::TriangleAlert).text_color(palette.warning),
            buttons: Vec::new(),
            focus: self.replace.question_focus.clone(),
            palette,
        }
        .button(
            "search-replace-confirm",
            "Replace",
            ButtonTone::Primary,
            answer(true, cx),
        )
        .button(
            "search-replace-cancel",
            "Cancel",
            ButtonTone::Plain,
            answer(false, cx),
        );
        Some(dialog_over_window(dialog, answer(false, cx), window, cx))
    }
}
