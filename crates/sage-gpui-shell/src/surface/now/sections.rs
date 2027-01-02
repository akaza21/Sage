use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex, v_flex};
use sage_core::time::now_millis;

use super::NowPage;
use super::model::SHORT_LIST;
use super::thread_rows::{only_thread, thread_list};
use sage_gpui_core::state::SurfacePage;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{Labeled as _, section_heading, tinted_icon};

impl NowPage {
    pub(super) fn section_head(
        &self,
        name: &'static str,
        id: &'static str,
        count: Option<usize>,
        page: SurfacePage,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> Div {
        let hover = palette.row_hover;
        h_flex()
            .h(px(30.0))
            .flex_shrink_0()
            .gap(px(9.0))
            .items_center()
            .child(section_heading(name, palette))
            .children(count.map(|count| {
                h_flex()
                    .h(px(20.0))
                    .px(px(6.0))
                    .rounded(px(6.0))
                    .bg(palette.row_selected)
                    .text_size(ui_px(11.5))
                    .font_medium()
                    .text_color(palette.text_secondary)
                    .child(count.to_string())
            }))
            .child(
                h_flex()
                    .id(id)
                    .debug_selector(move || id.to_owned())
                    .labeled(match page {
                        SurfacePage::Recents => "Open Recents",
                        _ => "Open Threads",
                    })
                    .tab_index(0)
                    .size(px(22.0))
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .focus_visible(move |s| s.bg(hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.update(cx, |s, cx| s.open_surface_page(page, cx));
                    }))
                    .child(tinted_icon(
                        IconName::ChevronRight,
                        13.0,
                        palette.text_muted,
                    )),
            )
    }

    fn render_running(&self, palette: &SagePalette, cx: &Context<Self>) -> Div {
        let running = &self.model.running;
        let hidden = running.len() > SHORT_LIST;
        let shown = if self.running_expanded {
            running.len()
        } else {
            running.len().min(SHORT_LIST)
        };
        let hover = palette.text_primary;
        let (toggle, icon) = if self.running_expanded {
            ("Show less", IconName::ChevronUp)
        } else {
            ("Expand", IconName::ChevronDown)
        };
        let count = Some(running.len());
        v_flex()
            .child(
                self.section_head(
                    "Running",
                    "now-running-all",
                    count,
                    SurfacePage::Threads,
                    palette,
                    cx,
                )
                .when(hidden, |head| {
                    head.child(div().flex_1()).child(
                        h_flex()
                            .id("now-running-expand")
                            .debug_selector(|| "now-running-expand".to_owned())
                            .role(Role::Button)
                            .aria_label(toggle)
                            .tab_index(0)
                            .gap(px(6.0))
                            .items_center()
                            .cursor_pointer()
                            .text_size(ui_px(12.0))
                            .font_medium()
                            .text_color(palette.text_muted)
                            .hover(move |s| s.text_color(hover))
                            .focus_visible(move |s| s.text_color(hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.running_expanded = !this.running_expanded;
                                cx.notify();
                            }))
                            .child(toggle)
                            .child(Icon::new(icon).size(px(12.0))),
                    )
                }),
            )
            .child(thread_list(
                &self.state,
                &running[..shown],
                now_millis(),
                !self.state.read(cx).hosts.records.is_empty(),
                palette,
            ))
    }

    fn render_results(&self, palette: &SagePalette, cx: &Context<Self>) -> Div {
        let results = &self.model.results;
        let shown = &results[..results.len().min(SHORT_LIST)];
        v_flex()
            .child(self.section_head(
                "Recent results",
                "now-results-all",
                None,
                SurfacePage::Recents,
                palette,
                cx,
            ))
            .child(thread_list(
                &self.state,
                shown,
                now_millis(),
                !self.state.read(cx).hosts.records.is_empty(),
                palette,
            ))
    }

    pub(super) fn render_columns(
        &self,
        stacked: bool,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        if let Some(thread) = self.model.only_running() {
            return v_flex()
                .mt(px(30.0))
                .child(self.section_head(
                    "Running",
                    "now-running-all",
                    Some(1),
                    SurfacePage::Threads,
                    palette,
                    cx,
                ))
                .child(only_thread(&self.state, thread, palette))
                .into_any_element();
        }
        let expanded = self.running_expanded && self.model.running.len() > SHORT_LIST;
        let shows_results =
            !self.model.results.is_empty() && self.state.read(cx).surface_prefs.recent_results;
        let shows_inbox = self.model.error.is_none() || !self.model.inbox.is_empty();
        let activity = v_flex()
            .gap(px(18.0))
            .when(!self.model.running.is_empty(), |column| {
                column.child(self.render_running(palette, cx))
            })
            .when(shows_results && !expanded, |column| {
                column.child(self.render_results(palette, cx))
            });
        div()
            .mt(px(if self.away_summary(cx).is_some() {
                12.0
            } else {
                24.0
            }))
            .flex()
            .map(|columns| {
                if stacked {
                    columns.flex_col().gap(px(28.0))
                } else {
                    columns.flex_row().items_start().gap(px(65.0))
                }
            })
            .when(shows_inbox, |columns| {
                columns.child(self.render_inbox(palette, cx).flex_1().min_w_0())
            })
            .child(if stacked || !shows_inbox {
                activity.w_full()
            } else {
                activity.w(px(382.0)).flex_shrink_0()
            })
            .into_any_element()
    }
}
