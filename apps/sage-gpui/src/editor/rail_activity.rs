//! Editor Mode `48px` Activity Rail strip and deterministic hover tooltip overlay.

use std::rc::Rc;

use gpui::{AnyElement, App, FontWeight, deferred, div, prelude::*, px};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::state::EditorRailTab;
use crate::theme::SagePalette;

pub(super) const ACTIVITY_RAIL_WIDTH_PX: f32 = 48.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RailTooltipAnchor {
    TopIndex(usize),
    BottomSettings,
}

type HoverTipCb = Rc<dyn Fn(RailTooltipAnchor, &'static str, bool, &mut App)>;
type SelectTabCb = Rc<dyn Fn(EditorRailTab, &mut App)>;

pub(super) struct ActivityRailCallbacks {
    pub(super) on_hover_tip: HoverTipCb,
    pub(super) on_select_tab: SelectTabCb,
    pub(super) on_open_settings: Box<dyn Fn(&mut App)>,
}

pub(super) fn render_activity_rail(
    active_tab: EditorRailTab,
    collapsed: bool,
    dirty_count: usize,
    palette: SagePalette,
    callbacks: ActivityRailCallbacks,
) -> impl IntoElement {
    const ITEMS: [(EditorRailTab, &str, AssetIcon, &str); 4] = [
        (
            EditorRailTab::Explorer,
            "editor-rail-explorer",
            AssetIcon::Folder,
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
            EditorRailTab::Outline,
            "editor-rail-outline",
            AssetIcon::ListTree,
            "Outline",
        ),
    ];

    let mut rail = v_flex()
        .w(px(ACTIVITY_RAIL_WIDTH_PX))
        .flex_shrink_0()
        .h_full()
        .items_center()
        .gap(px(4.0))
        .pt(px(6.0))
        .pb(px(10.0))
        .bg(palette.window)
        .border_r_1()
        .border_color(palette.hairline);

    for (idx, (tab, id, icon, tip)) in ITEMS.into_iter().enumerate() {
        let active = !collapsed && active_tab == tab;
        let show_badge = tab == EditorRailTab::Git && dirty_count > 0;
        let badge = if dirty_count > 99 {
            "99+".to_owned()
        } else {
            dirty_count.to_string()
        };
        let anchor = RailTooltipAnchor::TopIndex(idx);
        let on_hover = callbacks.on_hover_tip.clone();
        let on_select = callbacks.on_select_tab.clone();
        rail = rail.child(
            div()
                .w_full()
                .h(px(40.0))
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .when(active, |wrap| {
                    wrap.child(
                        div()
                            .absolute()
                            .left_0()
                            .w(px(3.0))
                            .h(px(18.0))
                            .rounded_r(px(2.0))
                            .bg(palette.accent),
                    )
                })
                .child(
                    h_flex()
                        .id(id)
                        .size(px(36.0))
                        .rounded(px(8.0))
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(active, |b| b.bg(palette.row_selected))
                        .when(!active, |b| b.hover(move |s| s.bg(palette.row_hover)))
                        .on_hover(move |hovered: &bool, _, cx| {
                            on_hover(anchor, tip, *hovered, cx);
                        })
                        .child(Icon::new(icon).size(px(16.0)).text_color(if active {
                            palette.text_primary
                        } else {
                            palette.text_muted
                        }))
                        .on_click(move |_, _, cx| {
                            on_select(tab, cx);
                        }),
                )
                .when(show_badge, |wrap| {
                    wrap.child(
                        div()
                            .absolute()
                            .bottom(px(3.0))
                            .right(px(4.0))
                            .min_w(px(15.0))
                            .h(px(14.0))
                            .px(px(3.0))
                            .rounded_full()
                            .bg(palette.accent)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(8.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_inverse)
                            .child(badge),
                    )
                }),
        );
    }

    let settings_anchor = RailTooltipAnchor::BottomSettings;
    let settings_tip = crate::platform::label("Settings (Cmd+,)", "Settings (Ctrl+,)");
    let on_hover_settings = callbacks.on_hover_tip;
    let on_open_settings = callbacks.on_open_settings;
    rail.child(div().flex_1()).child(
        h_flex()
            .id("editor-rail-settings")
            .role(gpui::Role::Button)
            .aria_label(settings_tip)
            .size(px(36.0))
            .rounded(px(8.0))
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(palette.row_hover))
            .on_hover(move |hovered: &bool, _, cx| {
                on_hover_settings(settings_anchor, settings_tip, *hovered, cx);
            })
            .child(
                Icon::new(AssetIcon::Settings)
                    .size(px(16.0))
                    .text_color(palette.text_muted),
            )
            .on_click(move |_, _, cx| {
                on_open_settings(cx);
            }),
    )
}

pub(super) fn render_rail_tooltip(
    hovered_tip: Option<(RailTooltipAnchor, &'static str)>,
    palette: SagePalette,
) -> Option<AnyElement> {
    let (anchor, label) = hovered_tip?;
    let pill = div()
        .px_2()
        .py_1()
        .rounded(px(6.0))
        .bg(palette.popover)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_md()
        .text_xs()
        .whitespace_nowrap()
        .text_color(palette.text_primary)
        .child(label);
    let positioned = match anchor {
        RailTooltipAnchor::TopIndex(idx) => div()
            .absolute()
            .left(px(ACTIVITY_RAIL_WIDTH_PX + 6.0))
            .top(px(14.0 + idx as f32 * 44.0))
            .child(pill),
        RailTooltipAnchor::BottomSettings => div()
            .absolute()
            .left(px(ACTIVITY_RAIL_WIDTH_PX + 6.0))
            .bottom(px(14.0))
            .child(pill),
    };
    Some(deferred(positioned).with_priority(3).into_any_element())
}
