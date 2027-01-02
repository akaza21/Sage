use gpui::{
    Context, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::super::host_filter::{HostFiltered as _, bar_button, filter_button};
use super::super::page::search_field;
use super::super::row_list::ListPage as _;
use super::ThreadsPage;
use super::board::Grouping;
use super::filter::{ProjectFilter, ThreadFilter};
use super::layout::Layout;
use super::menus::{GROUPING, MARK_ALL_DONE, ORDER, PROJECTS};
use super::order::order_label;
use crate::shell::{MarkAllDone, OpenChatSearch, keys_of};
use sage_gpui_core::popover::{BoundsCell, bounds_tracker};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{
    KeyboardStop as _, Labeled as _, ReadAsDisabled as _, action_button, icon_button,
    segmented_bar, tinted_icon, words,
};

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
                words(30.0, palette.text_primary, "Threads")
                    .line_height(ui_px(38.0))
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(
                filter_button(
                    "threads-saved-views",
                    AssetIcon::Layers,
                    "Saved views".into(),
                    layout.is_narrow(),
                    palette,
                )
                .aria_label("Saved views")
                .on_click(cx.listener(|this, _, window, cx| this.toggle_saved_views(window, cx))),
            )
            .child(div().flex_1())
            .child(
                search_field(&self.search, palette)
                    .debug_selector(|| "threads-search".to_owned())
                    .when(empty && !layout.is_narrow(), |field| {
                        field.child(words(12.0, palette.text_muted, "/"))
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
                bar_button(id, palette)
                    .aria_label(label)
                    .aria_toggled(active.into())
                    .h_full()
                    .px(px(10.0))
                    .rounded(px(6.0))
                    .text_size(ui_px(13.0))
                    .when(active, |choice| {
                        choice
                            .bg(palette.row_selected)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.text_primary)
                    })
                    .hover(move |style| style.text_color(palette.text_primary))
                    .on_click(cx.listener(move |this, _, _, cx| this.show_board(board, cx)))
                    .child(Icon::new(icon).size(px(14.0)))
                    .when(!layout.is_narrow(), |choice| choice.child(label))
            }))
    }

    pub(super) fn render_filters(
        &self,
        layout: Layout,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let has_hosts = self.host.shown.is_offered(self.state.read(cx));
        let extra_menus = usize::from(self.board.shown) + usize::from(has_hosts);
        let is_tight = layout.is_narrow() || (layout == Layout::Mid && extra_menus > 0);
        let layout = if layout == Layout::Mid && extra_menus > 1 {
            Layout::Narrow
        } else {
            layout
        };
        let (tab_padding, count_gap) = match layout {
            Layout::Narrow | Layout::Compact => (5.0, 4.0),
            _ if is_tight => (7.0, 5.0),
            _ => (10.0, 7.0),
        };
        let tabs = ThreadFilter::EACH.into_iter().zip(self.table.counts);
        let tabs = tabs.map(|(filter, count)| {
            let active = filter == self.filter;
            bar_button(
                format!("threads-filter-{}", filter.as_str().to_lowercase()),
                palette,
            )
            .role(Role::Tab)
            .aria_label(format!("{}, {count}", filter.as_str()))
            .aria_selected(active)
            .px(px(tab_padding))
            .gap(px(count_gap))
            .font_weight(FontWeight::MEDIUM)
            .when(active, |tab| {
                tab.bg(palette.row_selected)
                    .text_color(palette.text_primary)
            })
            .hover(move |style| style.text_color(palette.text_primary))
            .on_click(cx.listener(move |this, _, _, cx| this.set_filter(filter, cx)))
            .child(filter.as_str())
            .child(
                div()
                    .font_weight(FontWeight::NORMAL)
                    .text_color(palette.text_muted)
                    .child(count.to_string()),
            )
        });
        let buttons = h_flex()
            .flex_shrink_0()
            .ml_auto()
            .gap(px(3.0))
            .items_center()
            .children(self.finished_threads(self.state.read(cx)).next().map(|_| {
                let keys = keys_of(&MarkAllDone, cx);
                let (id, name) = ("threads-mark-all-done", format!("{MARK_ALL_DONE} ({keys})"));
                let run = cx.listener(|this, _, _, cx| this.mark_all_done(cx));
                if is_tight {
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
                let name = self.board.grouping.as_str();
                let (id, icon) = ("threads-grouping", AssetIcon::Columns2);
                let button = filter_button(id, icon, name.into(), layout.is_narrow(), palette)
                    .aria_label(format!("Columns: {name}"));
                filters.child(opens_menu(button, GROUPING, &self.grouping_button, cx))
            })
            .child({
                let order = order_label(self.order);
                let is_grouped = self.list_group_by_host && !self.board.shown;
                let (name, label) = if self.has_pull_request {
                    let label = format!("Has pull request, sorted by {}", order.to_lowercase());
                    ("Has pull request", label)
                } else if is_grouped {
                    let label = format!("Grouped by host, sorted by {}", order.to_lowercase());
                    ("By host", label)
                } else {
                    (order, format!("Sorted by {}", order.to_lowercase()))
                };
                let (id, icon) = ("threads-order", AssetIcon::ListFilter);
                let button = filter_button(id, icon, name.into(), layout.is_narrow(), palette)
                    .when(self.has_pull_request || is_grouped, |button| {
                        button.text_color(palette.text_primary)
                    })
                    .aria_label(label);
                opens_menu(button, ORDER, &self.order_button, cx)
            })
            .child({
                let name = self.table.project_name(&self.project);
                let (icon, label) = (AssetIcon::Folder, format!("Project: {name}"));
                let button =
                    filter_button("threads-project", icon, name, layout.is_narrow(), palette)
                        .when(self.project != ProjectFilter::All, |button| {
                            button.text_color(palette.text_primary)
                        })
                        .aria_label(label);
                opens_menu(button, PROJECTS, &self.project_button, cx)
            })
            .children(self.render_host_button(layout.is_narrow(), cx))
            .child(
                render_icon_button(
                    "threads-collapse-all",
                    AssetIcon::ChevronsDownUp,
                    "Hide all side threads",
                    if self.expanded.is_empty() {
                        palette.text_disabled
                    } else {
                        palette.text_secondary
                    },
                    palette,
                )
                .on_click(cx.listener(|this, _, _, cx| this.collapse_all(cx))),
            );
        h_flex()
            .mt(px(20.0))
            .flex_shrink_0()
            .flex_wrap()
            .gap(px(3.0))
            .items_center()
            .child(
                h_flex()
                    .id("threads-filters")
                    .role(Role::TabList)
                    .max_w_full()
                    .gap(px(3.0))
                    .overflow_x_scroll()
                    .children(tabs),
            )
            .child(buttons)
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
        let list = self.state.read(cx).thread_list();
        let error = list.error();
        let has_more = list.has_more_pages();
        let loading_more = list.is_loading_more();
        let hint = match error {
            Some(error) => format!("Could not refresh threads: {error}"),
            None if self.board.shown => self.board_hint(),
            None => format!(
                "Space to peek · Enter to open · {} to switch threads",
                keys_of(&OpenChatSearch, cx)
            ),
        };
        let load_more = has_more.then(|| {
            action_button(
                "threads-load-more",
                if loading_more {
                    "Loading…"
                } else {
                    "Load more"
                },
                IconName::ChevronDown,
                loading_more,
                palette,
                cx.listener(|this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.load_more_threads(cx));
                }),
            )
        });
        h_flex()
            .h(px(44.0))
            .flex_shrink_0()
            .gap(px(8.0))
            .items_center()
            .text_size(ui_px(12.0))
            .text_color(palette.text_muted)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(error.is_some(), |hint| hint.text_color(palette.danger))
                    .child(hint),
            )
            .children(load_more)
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
            Grouping::Host => "Grouped by host",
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
        let color = if enabled {
            palette.text_secondary
        } else {
            palette.text_disabled
        };
        icon_button(id, tinted_icon(icon, 14.0, color), label)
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
    icon_button(id, tinted_icon(icon, 14.0, color), label)
        .tab_index(0)
        .keyboard_outline(&palette)
        .hover(move |style| style.bg(palette.row_hover))
}

fn opens_menu(
    button: Stateful<Div>,
    menu: &'static str,
    bounds: &BoundsCell,
    cx: &Context<ThreadsPage>,
) -> Stateful<Div> {
    button
        .on_click(cx.listener(move |this, _, window, cx| {
            this.toggle_menu(menu, None, window, cx);
        }))
        .child(bounds_tracker(bounds.clone()))
}
