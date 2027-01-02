//! Unified controls for `EditorOptions`: User / `<ProjectName> (Workspace)` scope switch,
//! option search box, Modified filter toggle pill, plus legacy tab header compatibility.

use gpui::{ClickEvent, Context, Role, SharedString, div, prelude::*, px};
use gpui_component::input::Input;
use gpui_component::{Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::editor_choices::GROUPS;
use super::editor_options::{EditorOptions, Layer, OpenMenu, option_box};
use super::ui::{SegmentSize, search_box, segment_pill, segmented_bar};
use sage_gpui_core::popover::{BoundsCell, anchor_from_button_bounds, bounds_tracker};
use sage_gpui_core::state::SettingsSection;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{
    KeyboardStop as _, ReadAsDisabled as _, ghost_icon_button, text_button, tinted_icon, words,
};

impl EditorOptions {
    /// Unified Surface Settings toolbar: User / `<ProjectName> (Workspace)` switch,
    /// search input, and `Modified` filter toggle pill.
    pub(super) fn render_surface_controls(
        &self,
        count: usize,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let shown = self.layer(cx);
        let has_project = self.state.read(cx).active_repo_project().is_some();
        let ws_label = self.workspace_scope_label(cx);
        let modified_on = self.only_modified(cx);
        let modified_total = self.modified_count(cx);
        let is_searching = !self.search.read(cx).value().is_empty() || modified_on;

        let user_pill = segment_pill(
            "editor-options-user",
            "User",
            None,
            shown == Layer::User,
            SegmentSize::Regular,
            palette,
            cx.listener(|this, _, window, cx| this.show_layer(Layer::User, window, cx)),
        )
        .debug_selector(|| "editor-options-user".to_owned());

        let workspace_pill = if has_project {
            segment_pill(
                "editor-options-workspace",
                ws_label,
                None,
                shown == Layer::Workspace,
                SegmentSize::Regular,
                palette,
                cx.listener(|this, _, window, cx| this.show_layer(Layer::Workspace, window, cx)),
            )
            .debug_selector(|| "editor-options-workspace".to_owned())
            .into_any_element()
        } else {
            h_flex()
                .id("editor-options-workspace")
                .debug_selector(|| "editor-options-workspace".to_owned())
                .h(px(24.0))
                .px(px(9.0))
                .rounded(px(5.0))
                .text_size(ui_px(12.0))
                .text_color(palette.text_disabled)
                .cursor_default()
                .child(ws_label)
                .read_as_disabled(true)
                .into_any_element()
        };

        let scope_bar = segmented_bar(palette)
            .child(user_pill)
            .child(workspace_pill);
        let scope_note = if has_project {
            if shown == Layer::Workspace {
                "Editing overrides for this workspace only."
            } else {
                "Editing default options across all projects."
            }
        } else {
            "Open a project folder to set workspace-specific overrides."
        };

        let mod_label = if modified_total > 0 {
            format!("Modified ({modified_total})")
        } else {
            "Modified".to_owned()
        };
        let modified_pill = h_flex()
            .id("editor-options-modified-filter")
            .debug_selector(|| "editor-options-modified-filter".to_owned())
            .h(px(32.0))
            .px(px(11.0))
            .gap(px(6.0))
            .rounded(px(7.0))
            .border_1()
            .text_size(ui_px(12.0))
            .font_medium()
            .cursor_pointer()
            .choice_stop("Modified options only", modified_on, &palette)
            .when(modified_on, |el| {
                el.bg(palette.accent_surface)
                    .border_color(palette.accent)
                    .text_color(palette.accent_text)
            })
            .when(!modified_on, |el| {
                el.bg(palette.well())
                    .border_color(palette.hairline)
                    .text_color(palette.text_secondary)
                    .hover(move |s| {
                        s.bg(palette.row_hover)
                            .border_color(palette.hairline_strong)
                            .text_color(palette.text_primary)
                    })
            })
            .on_click(cx.listener(|this, _, _, cx| this.toggle_modified_filter(cx)))
            .child(tinted_icon(
                AssetIcon::ListFilter,
                13.0,
                if modified_on {
                    palette.accent
                } else {
                    palette.text_muted
                },
            ))
            .child(mod_label);

        let match_label = match count {
            1 => "1 option".to_owned(),
            n => format!("{n} options"),
        };

        v_flex()
            .w_full()
            .gap(px(10.0))
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap_x_3()
                    .gap_y_2()
                    .child(scope_bar)
                    .child(words(11.5, palette.text_muted, scope_note)),
            )
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(200.0))
                            .debug_selector(|| "editor-options-search".to_owned())
                            .child(search_box(&self.search, palette)),
                    )
                    .child(modified_pill)
                    .when(is_searching, |row| {
                        row.child(words(11.5, palette.text_muted, match_label).flex_shrink_0())
                    }),
            )
    }

    pub(super) fn render_head(
        &self,
        count: usize,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let filter = BoundsCell::default();
        let is_searching = !self.search.read(cx).value().is_empty();
        let state = self.state.clone();
        let shown = self.layer(cx);
        let has_project = state.read(cx).active_repo_project().is_some();
        let ws_label = self.workspace_scope_label(cx);
        let layers: Vec<(&'static str, String, Layer)> = if has_project {
            vec![
                ("editor-options-user", "User".to_owned(), Layer::User),
                ("editor-options-workspace", ws_label, Layer::Workspace),
            ]
        } else {
            vec![("editor-options-user", "User".to_owned(), Layer::User)]
        };
        let layers: Vec<_> = layers
            .into_iter()
            .map(|(id, label, layer)| {
                let is_shown = layer == shown;
                div()
                    .id(id)
                    .debug_selector(move || id.to_owned())
                    .role(Role::Tab)
                    .aria_label(label.clone())
                    .aria_selected(is_shown)
                    .tab_index(0)
                    .h_full()
                    .flex()
                    .items_center()
                    .px(px(10.0))
                    .border_b_2()
                    .border_color(gpui::transparent_black())
                    .text_size(ui_px(13.0))
                    .text_color(palette.text_secondary)
                    .cursor_pointer()
                    .hover(move |tab| tab.text_color(palette.text_primary))
                    .focus_visible(move |tab| tab.bg(palette.row_selected))
                    .when(is_shown, |tab| {
                        tab.border_color(palette.accent)
                            .text_color(palette.text_primary)
                    })
                    .child(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_layer(layer, window, cx);
                    }))
            })
            .collect();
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
                            Input::new(&self.search)
                                .small()
                                .appearance(false)
                                .bordered(false),
                        ),
                    )
                    .when(is_searching, |search| {
                        search.child(
                            words(12.0, palette.text_muted, count)
                                .flex_shrink_0()
                                .px(px(4.0)),
                        )
                    })
                    .child(
                        ghost_icon_button(
                            "editor-options-clear",
                            AssetIcon::Eraser,
                            "Clear Settings Search Input",
                        )
                        .with_size(px(20.0))
                        .disabled(!is_searching)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.search_for("", window, cx);
                        })),
                    )
                    .child(
                        div().child(bounds_tracker(filter.clone())).child(
                            ghost_icon_button(
                                "editor-options-filter-button",
                                AssetIcon::ListFilter,
                                "Filter Settings",
                            )
                            .with_size(px(20.0))
                            .on_click(cx.listener(
                                move |this, event: &ClickEvent, _, cx| {
                                    this.open_menu(
                                        OpenMenu::Filter,
                                        anchor_from_button_bounds(&filter, event.position()),
                                        cx,
                                    );
                                },
                            )),
                        ),
                    ),
            )
            .child(
                h_flex()
                    .h(px(36.0))
                    .mt(px(6.0))
                    .justify_between()
                    .border_b_1()
                    .border_color(palette.hairline)
                    .child(h_flex().h_full().gap(px(4.0)).children(layers))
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
                .text_size(ui_px(13.0))
                .cursor_pointer()
                .hover(move |row| row.bg(palette.row_hover))
                .focus_visible(move |row| row.bg(palette.row_selected))
                .when(is_current, |row| row.font_semibold())
                .when(count == 0, |row| row.text_color(palette.text_disabled))
                .child(GROUPS[group])
                .child(
                    div()
                        .text_size(ui_px(11.0))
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
