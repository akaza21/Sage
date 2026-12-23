//! What the Editor tab adds around the options: search, filter and the list of groups.

use gpui::{ClickEvent, Context, Role, SharedString, div, prelude::*, px};
use gpui_component::input::Input;
use gpui_component::{Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::editor_choices::GROUPS;
use super::editor_options::{EditorOptions, OpenMenu, TabParts, option_box};
use crate::state::SettingsSection;
use crate::theme::SagePalette;
use crate::ui::{ghost_icon_button, text_button};

impl EditorOptions {
    pub(super) fn render_head(
        &self,
        tab: &TabParts,
        count: usize,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_searching = !tab.search.read(cx).value().is_empty();
        let state = self.state.clone();
        let count = match count {
            1 => "1 Setting Found".to_owned(),
            count => format!("{count} Settings Found"),
        };
        v_flex()
            .flex_shrink_0()
            .child(
                option_box(palette)
                    .mt(px(12.0))
                    .pr(px(4.0))
                    .gap(px(2.0))
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&tab.search)
                                .small()
                                .appearance(false)
                                .bordered(false),
                        ),
                    )
                    .when(is_searching, |search| {
                        search.child(
                            div()
                                .flex_shrink_0()
                                .px(px(4.0))
                                .text_size(px(12.0))
                                .text_color(palette.text_muted)
                                .child(count),
                        )
                    })
                    .child(
                        ghost_icon_button(
                            "editor-options-clear",
                            AssetIcon::Eraser,
                            "Clear Settings Search Input",
                        )
                        .disabled(!is_searching)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.search_for("", window, cx);
                        })),
                    )
                    .child(
                        ghost_icon_button(
                            "editor-options-filter-button",
                            AssetIcon::ListFilter,
                            "Filter Settings",
                        )
                        .on_click(cx.listener(
                            |this, event: &ClickEvent, _, cx| {
                                this.open_menu(OpenMenu::Filter, event.position(), cx);
                            },
                        )),
                    ),
            )
            .child(
                h_flex()
                    .h(px(36.0))
                    .mt(px(6.0))
                    .justify_end()
                    .border_b_1()
                    .border_color(palette.hairline)
                    .child(
                        text_button("editor-sage-settings", "Sage Settings", &palette)
                            .debug_selector(|| "editor-sage-settings".to_owned())
                            .gap(px(4.0))
                            .text_color(palette.accent_text)
                            .child(Icon::new(AssetIcon::ArrowUpRight).size(px(12.0)))
                            .on_click(move |_, _, cx| {
                                state.update(cx, |state, cx| {
                                    state.open_settings_section(SettingsSection::Appearance, cx);
                                });
                            }),
                    ),
            )
    }

    pub(super) fn render_group_list(
        &self,
        current: usize,
        counts: [usize; GROUPS.len()],
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let rows = counts.into_iter().enumerate().map(|(group, count)| {
            let is_current = group == current;
            h_flex()
                .id(("editor-options-group", group))
                .debug_selector(move || format!("editor-options-group-{group}"))
                .role(Role::Button)
                .aria_label(GROUPS[group])
                .tab_index(0)
                .h(px(24.0))
                .px(px(8.0))
                .justify_between()
                .rounded(px(4.0))
                .text_size(px(13.0))
                .cursor_pointer()
                .hover(move |row| row.bg(palette.row_hover))
                .focus_visible(move |row| row.bg(palette.row_selected))
                .when(is_current, |row| row.font_semibold())
                .when(count == 0, |row| row.text_color(palette.text_disabled))
                .child(GROUPS[group])
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(palette.text_muted)
                        .children((count > 0).then(|| SharedString::from(count.to_string()))),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(tab) = &mut this.tab {
                        tab.group = group;
                        let above = counts[..group].iter().filter(|count| **count > 0);
                        tab.scroll.scroll_to_top_of_item(above.count());
                        cx.notify();
                    }
                }))
        });
        v_flex()
            .w(px(200.0))
            .flex_shrink_0()
            .pt(px(12.0))
            .children(rows)
    }
}
