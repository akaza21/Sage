//! `44px` left bar of the Editor: one button per side bar view, Settings at the bottom.

use gpui::{Context, Div, FontWeight, SharedString, div, prelude::*, px};
use gpui_component::{Icon, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::state::EditorRailTab;
use crate::theme::SagePalette;
use crate::ui::icon_button;

use super::rail::EditorRail;

pub(super) const ACTIVITY_BAR_WIDTH_PX: f32 = 44.0;

const VIEWS: [(EditorRailTab, &str, AssetIcon, &str); 4] = [
    (
        EditorRailTab::Explorer,
        "editor-rail-explorer",
        AssetIcon::Files,
        "Explorer",
    ),
    (
        EditorRailTab::Search,
        "editor-rail-search",
        AssetIcon::Search,
        "Search",
    ),
    (
        EditorRailTab::Git,
        "editor-rail-git",
        AssetIcon::GitBranch,
        "Source Control",
    ),
    (
        EditorRailTab::PullRequest,
        "editor-rail-pull-request",
        AssetIcon::GitPullRequest,
        "Pull Request",
    ),
];

pub(super) fn render_activity_bar(
    open_view: Option<EditorRailTab>,
    change_count: usize,
    palette: SagePalette,
    cx: &mut Context<EditorRail>,
) -> Div {
    v_flex()
        .w(px(ACTIVITY_BAR_WIDTH_PX))
        .h_full()
        .flex_shrink_0()
        .items_center()
        .gap(px(12.0))
        .py(px(5.0))
        .children(VIEWS.map(|(view, id, icon, label)| {
            bar_button(id, icon, label, open_view == Some(view), palette)
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_view(view, cx)))
                .when(view == EditorRailTab::Git && change_count > 0, |button| {
                    button.child(change_badge(change_count, palette))
                })
        }))
        .child(div().flex_1())
        .child(
            bar_button(
                "editor-rail-settings",
                AssetIcon::Settings,
                crate::platform::label("Settings (Cmd+,)", "Settings (Ctrl+,)"),
                false,
                palette,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.state.update(cx, |s, cx| s.open_settings(cx));
            })),
        )
}

fn bar_button(
    id: &'static str,
    icon: AssetIcon,
    label: &'static str,
    open: bool,
    palette: SagePalette,
) -> gpui::Stateful<Div> {
    icon_button(id, Icon::new(icon).size(px(20.0)), label)
        .debug_selector(move || id.to_owned())
        .relative()
        .size(px(32.0))
        .rounded(px(4.0))
        .text_color(palette.text_muted)
        .hover(move |button| button.text_color(palette.text_primary))
        .when(open, |button| {
            button
                .bg(palette.row_selected)
                .text_color(palette.text_primary)
        })
}

fn change_badge(count: usize, palette: SagePalette) -> Div {
    let label: SharedString = if count > 99 {
        "99+".into()
    } else {
        count.to_string().into()
    };
    div()
        .absolute()
        .bottom(px(1.0))
        .right(px(0.0))
        .min_w(px(15.0))
        .h(px(15.0))
        .px(px(4.0))
        .rounded_full()
        .bg(palette.accent)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(9.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.text_inverse)
        .child(label)
}
