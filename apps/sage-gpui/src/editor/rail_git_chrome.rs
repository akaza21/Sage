//! Source Control top chrome: header with Tree/Flat toggle, pinned filter input, and cap banner.

use gpui::{AnyElement, Context, FontWeight, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::tooltip::Tooltip;
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::runtime::MAX_GIT_CHANGES;
use crate::theme::SagePalette;

use super::rail::EditorRail;
use super::rail_git::GitRailState;
use super::rail_git_tree::{ScmViewMode, truncated_cap_banner_text};

pub(super) fn render_scm_header(
    header_title: String,
    view_mode: ScmViewMode,
    palette: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    let mode_tip = if view_mode == ScmViewMode::Tree {
        "Switch to Flat List"
    } else {
        "Switch to Folder Tree"
    };

    h_flex()
        .h(px(44.0))
        .px_3()
        .items_center()
        .justify_between()
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_muted)
                .truncate()
                .child(header_title),
        )
        .child(
            h_flex()
                .gap(px(2.0))
                .flex_shrink_0()
                .child(
                    h_flex()
                        .id("rail-git-view-mode")
                        .size(px(26.0))
                        .rounded(px(6.0))
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(view_mode == ScmViewMode::Tree, |d| {
                            d.bg(palette.row_selected)
                        })
                        .hover(move |s| s.bg(palette.row_hover))
                        .tooltip(move |window, cx| Tooltip::new(mode_tip).build(window, cx))
                        .child(
                            Icon::new(if view_mode == ScmViewMode::Tree {
                                AssetIcon::ListTree
                            } else {
                                AssetIcon::Layers
                            })
                            .size(px(14.0))
                            .text_color(
                                if view_mode == ScmViewMode::Tree {
                                    palette.text_primary
                                } else {
                                    palette.text_muted
                                },
                            ),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.git.toggle_view_mode(view_mode, cx);
                        })),
                )
                .child(
                    h_flex()
                        .id("rail-git-refresh")
                        .size(px(26.0))
                        .rounded(px(6.0))
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(palette.row_hover))
                        .tooltip(|window, cx| Tooltip::new("Refresh Git status").build(window, cx))
                        .child(
                            Icon::new(AssetIcon::RefreshCw)
                                .size(px(14.0))
                                .text_color(palette.text_muted),
                        )
                        .on_click(
                            cx.listener(|this, _, _, cx| this.git.refresh_status(&this.state, cx)),
                        ),
                ),
        )
        .into_any_element()
}

pub(super) fn render_scm_filter_bar(git: &GitRailState, palette: SagePalette) -> AnyElement {
    div()
        .px_2()
        .py_1p5()
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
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
                        Input::new(&git.filter_input)
                            .small()
                            .appearance(false)
                            .bordered(false)
                            .cleanable(true)
                            .text_size(px(13.0))
                            .p_0(),
                    ),
                ),
        )
        .into_any_element()
}

pub(super) fn render_truncated_cap_strip(p: SagePalette) -> AnyElement {
    h_flex()
        .mx_2()
        .mb_1p5()
        .px_2()
        .py_1()
        .gap_1p5()
        .items_center()
        .rounded(px(6.0))
        .bg(p.subcard)
        .border_1()
        .border_color(p.hairline)
        .child(
            Icon::new(IconName::Info)
                .size(px(12.0))
                .flex_shrink_0()
                .text_color(p.warning),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(11.0))
                .text_color(p.text_muted)
                .child(truncated_cap_banner_text(MAX_GIT_CHANGES)),
        )
        .into_any_element()
}

pub(super) fn render_discard_all_confirm(
    git: &GitRailState,
    root_idx: usize,
    rid: String,
    p: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    v_flex()
        .mx_2()
        .mb_1p5()
        .p_2()
        .gap_1()
        .rounded(px(6.0))
        .bg(p.danger_surface)
        .border_1()
        .border_color(p.danger)
        .child(
            div()
                .text_xs()
                .text_color(p.text_primary)
                .child("Discard all tracked unstaged changes? Staged & untracked files stay."),
        )
        .child(
            h_flex()
                .gap_1()
                .child(
                    Button::new(("scm-disc-all-ok", root_idx))
                        .xsmall()
                        .danger()
                        .disabled(git.busy)
                        .label("Discard All")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.git
                                .discard_all_safe_in_root(&this.state, rid.clone(), cx);
                        })),
                )
                .child(
                    Button::new(("scm-disc-all-no", root_idx))
                        .xsmall()
                        .ghost()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.git.confirm_discard_all_root = None;
                            cx.notify();
                        })),
                ),
        )
        .into_any_element()
}
