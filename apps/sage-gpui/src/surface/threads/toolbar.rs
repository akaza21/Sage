use gpui::{
    Context, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px, transparent_black,
};
use gpui_component::{Icon, IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::super::page::search_field;
use super::super::row_list::ListPage as _;
use super::ThreadsPage;
use super::board::Grouping;
use super::filter::{ProjectFilter, ThreadFilter};
use super::layout::Layout;
use super::menus::{GROUPING, MARK_ALL_DONE, ORDER, PROJECTS};
use crate::popover::bounds_tracker;
use crate::shell::{MarkAllDone, OpenChatSearch, keys_of};
use crate::theme::SagePalette;
use crate::ui::{Labeled as _, ReadAsDisabled as _, action_button, icon_button, segmented_bar};

impl ThreadsPage {
    pub(super) fn render_header(
        &self,
        layout: Layout,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let empty = self.search.read(cx).value().is_empty();
        h_flex()
            .h(px(38.0))
            .flex_shrink_0()
            .gap(px(14.0))
            .items_center()
            .child(
                div()
                    .text_size(px(30.0))
                    .line_height(px(38.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.text_primary)
                    .child("Threads"),
            )
            .child(
                render_menu_button(
                    "threads-saved-views",
                    AssetIcon::Layers,
                    "Saved views".into(),
                    layout,
                    palette,
                )
                .aria_label("Saved views")
                .on_click(cx.listener(|this, _, window, cx| this.toggle_saved_views(window, cx))),
            )
            .child(div().flex_1())
            .child(
                search_field(&self.search, palette)
                    .debug_selector(|| "threads-search".to_owned())
                    .when(empty && layout != Layout::Narrow, |field| {
                        field.child(
                            div()
                                .text_size(px(12.0))
                                .text_color(palette.text_muted)
                                .child("/"),
                        )
                    }),
            )
            .child(self.render_layout_toggle(layout, palette, cx))
    }

    fn render_layout_toggle(
        &self,
        layout: Layout,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let choices = [
            ("threads-as-list", "List", AssetIcon::ListTree, false),
            ("threads-as-board", "Board", AssetIcon::Columns2, true),
        ];
        segmented_bar(palette)
            .flex_shrink_0()
            .flex_nowrap()
            .h(px(34.0))
            .rounded(px(9.0))
            .children(choices.map(|(id, label, icon, board)| {
                let active = self.board.shown == board;
                h_flex()
                    .id(id)
                    .debug_selector(move || id.to_owned())
                    .role(Role::Button)
                    .aria_label(label)
                    .aria_toggled(active.into())
                    .tab_index(0)
                    .h_full()
                    .px(px(10.0))
                    .gap(px(7.0))
                    .items_center()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(transparent_black())
                    .cursor_pointer()
                    .text_size(px(13.0))
                    .text_color(palette.text_secondary)
                    .when(active, |choice| {
                        choice
                            .bg(palette.row_selected)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.text_primary)
                    })
                    .hover(move |style| style.text_color(palette.text_primary))
                    .focus_visible(move |style| style.border_color(palette.accent))
                    .on_click(cx.listener(move |this, _, _, cx| this.show_board(board, cx)))
                    .child(Icon::new(icon).size(px(14.0)))
                    .when(layout != Layout::Narrow, |choice| choice.child(label))
            }))
    }

    pub(super) fn render_filters(
        &self,
        layout: Layout,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let tabs = ThreadFilter::EACH.into_iter().zip(self.table.counts);
        let tabs = tabs.map(|(filter, count)| {
            let active = filter == self.filter;
            h_flex()
                .id(filter.selector())
                .debug_selector(move || filter.selector().to_owned())
                .role(Role::Tab)
                .aria_label(format!("{}, {count}", filter.label()))
                .aria_selected(active)
                .tab_index(0)
                .h(px(30.0))
                .px(px(if layout == Layout::Narrow { 7.0 } else { 10.0 }))
                .gap(px(if layout == Layout::Narrow { 5.0 } else { 7.0 }))
                .flex_shrink_0()
                .items_center()
                .rounded(px(7.0))
                .border_1()
                .border_color(transparent_black())
                .cursor_pointer()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if active {
                    palette.text_primary
                } else {
                    palette.text_secondary
                })
                .when(active, |tab| tab.bg(palette.row_selected))
                .hover(move |style| style.text_color(palette.text_primary))
                .focus_visible(move |style| style.border_color(palette.accent))
                .on_click(cx.listener(move |this, _, _, cx| this.set_filter(filter, cx)))
                .child(filter.label())
                .child(
                    div()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(palette.text_muted)
                        .child(count.to_string()),
                )
        });
        h_flex()
            .mt(px(20.0))
            .h(px(30.0))
            .flex_shrink_0()
            .gap(px(3.0))
            .items_center()
            .child(
                h_flex()
                    .id("threads-filters")
                    .role(Role::TabList)
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.0))
                    .overflow_x_scroll()
                    .children(tabs),
            )
            .children(self.finished_threads(self.state.read(cx)).next().map(|_| {
                let keys = keys_of(&MarkAllDone, cx);
                let (id, name) = ("threads-mark-all-done", format!("{MARK_ALL_DONE} ({keys})"));
                let run = cx.listener(|this, _, _, cx| this.mark_all_done(cx));
                if layout == Layout::Narrow {
                    render_icon_button(id, IconName::Check, name, palette.text_secondary, palette)
                        .on_click(run)
                        .into_any_element()
                } else {
                    action_button(id, MARK_ALL_DONE, IconName::Check, false, palette, run)
                        .tab_index(0)
                        .labeled(name)
                        .into_any_element()
                }
            }))
            .when(self.board.shown, |filters| {
                let name = self.board.grouping.label();
                let icon = AssetIcon::Columns2;
                filters.child(
                    render_menu_button("threads-grouping", icon, name.into(), layout, palette)
                        .aria_label(format!("Columns: {name}"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_menu(GROUPING, None, window, cx);
                        }))
                        .child(bounds_tracker(self.grouping_button.clone())),
                )
            })
            .child({
                let order = self.order.label();
                let (name, label) = if self.has_pull_request {
                    let label = format!("Has pull request, sorted by {}", order.to_lowercase());
                    ("Has pull request", label)
                } else {
                    (order, format!("Sorted by {}", order.to_lowercase()))
                };
                let icon = AssetIcon::ListFilter;
                render_menu_button("threads-order", icon, name.into(), layout, palette)
                    .when(self.has_pull_request, |button| {
                        button.text_color(palette.text_primary)
                    })
                    .aria_label(label)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_menu(ORDER, None, window, cx);
                    }))
                    .child(bounds_tracker(self.order_button.clone()))
            })
            .child({
                let name = self.table.project_name(&self.project);
                let label = format!("Project: {name}");
                render_menu_button("threads-project", AssetIcon::Folder, name, layout, palette)
                    .when(self.project != ProjectFilter::All, |button| {
                        button.text_color(palette.text_primary)
                    })
                    .aria_label(label)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_menu(PROJECTS, None, window, cx);
                    }))
                    .child(bounds_tracker(self.project_button.clone()))
            })
            .child(
                render_icon_button(
                    "threads-collapse-all",
                    AssetIcon::ChevronsDownUp,
                    "Hide all subagents",
                    if self.expanded.is_empty() {
                        palette.text_disabled
                    } else {
                        palette.text_secondary
                    },
                    palette,
                )
                .on_click(cx.listener(|this, _, _, cx| this.collapse_all(cx))),
            )
    }

    pub(super) fn render_footer(
        &self,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let total = self.table.threads.len();
        let (top, bottom) = (
            -self.list.scroll.offset().y,
            self.list.scroll.max_offset().y,
        );
        let more_below = top + px(1.0) < bottom;
        let overdrawn = usize::from(more_below && self.visible.len() > 1);
        let last = self.table.items.len().min(self.visible.end) - overdrawn;
        let shown = self.table.items.get(self.visible.start..last);
        let range = shown.and_then(|items| {
            let (first, last) = (items.first()?.thread() + 1, items.last()?.thread() + 1);
            Some(format!("{first}–{last} of {total}"))
        });
        let range = range.filter(|_| !self.board.shown);
        let count = self.board.shown.then(|| match total {
            1 => "1 thread".to_owned(),
            total => format!("{total} threads"),
        });
        let error = self.state.read(cx).thread_list().error();
        let hint = match error {
            Some(error) => format!("Couldn't refresh threads: {error}"),
            None if self.board.shown => self.board_hint(),
            None => format!(
                "Space to peek · Enter to open · {} to switch threads",
                keys_of(&OpenChatSearch, cx)
            ),
        };
        h_flex()
            .h(px(44.0))
            .flex_shrink_0()
            .gap(px(8.0))
            .items_center()
            .text_size(px(12.0))
            .text_color(palette.text_muted)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(error.is_some(), |hint| hint.text_color(palette.danger))
                    .child(hint),
            )
            .children(count)
            .children(range.map(|range| {
                h_flex()
                    .debug_selector(|| "threads-range".to_owned())
                    .flex_shrink_0()
                    .gap(px(4.0))
                    .items_center()
                    .child(range)
                    .child(self.render_page_button(-1.0, top > px(0.0), palette, cx))
                    .child(self.render_page_button(1.0, more_below, palette, cx))
            }))
    }

    fn board_hint(&self) -> String {
        let grouped = match self.board.grouping {
            Grouping::Status => "Grouped by status",
            Grouping::Project => "Grouped by project",
        };
        let keys = self.board_move_hint().unwrap_or_default();
        format!("{grouped} · Space to peek · Enter to open{keys}")
    }

    fn render_page_button(
        &self,
        direction: f32,
        enabled: bool,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let (id, icon, label) = if direction < 0.0 {
            (
                "threads-previous",
                IconName::ChevronLeft,
                "Previous threads",
            )
        } else {
            ("threads-next", IconName::ChevronRight, "Next threads")
        };
        icon_button(
            id,
            Icon::new(icon).size(px(14.0)).text_color(if enabled {
                palette.text_secondary
            } else {
                palette.text_disabled
            }),
            label,
        )
        .debug_selector(move || id.to_owned())
        .when(enabled, |button| {
            button
                .hover(move |style| style.bg(palette.row_hover))
                .on_click(cx.listener(move |this, _, _, cx| this.scroll_page(direction, cx)))
        })
        .read_as_disabled(!enabled)
    }
}

fn render_icon_button(
    id: &'static str,
    icon: impl Into<Icon>,
    label: impl Into<SharedString>,
    color: Hsla,
    palette: SagePalette,
) -> Stateful<Div> {
    icon_button(id, icon.into().size(px(14.0)).text_color(color), label)
        .debug_selector(move || id.to_owned())
        .tab_index(0)
        .border_1()
        .border_color(transparent_black())
        .hover(move |style| style.bg(palette.row_hover))
        .focus_visible(move |style| style.border_color(palette.accent))
}

fn render_menu_button(
    id: &'static str,
    icon: AssetIcon,
    name: SharedString,
    layout: Layout,
    palette: SagePalette,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .debug_selector(move || id.to_owned())
        .relative()
        .tab_index(0)
        .h(px(30.0))
        .px(px(9.0))
        .gap(px(7.0))
        .flex_shrink_0()
        .items_center()
        .rounded(px(7.0))
        .border_1()
        .border_color(transparent_black())
        .cursor_pointer()
        .text_size(px(12.5))
        .text_color(palette.text_secondary)
        .hover(move |style| style.bg(palette.row_hover))
        .focus_visible(move |style| style.border_color(palette.accent))
        .role(Role::Button)
        .child(Icon::new(icon).size(px(13.0)))
        .when(layout != Layout::Narrow, |button| {
            button.child(div().max_w(px(180.0)).truncate().child(name))
        })
        .child(Icon::new(IconName::ChevronDown).size(px(12.0)))
}
