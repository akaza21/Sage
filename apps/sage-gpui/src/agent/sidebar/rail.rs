//! `48px` Left Icon Rail (`S01`, `S15`) with curated harness status rings.

use gpui::{
    Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{IconName, Selectable as _, Sizable as _, v_flex};
use sage_domain::harness::HarnessDefinition;

use crate::agent::brand_color;
use crate::state::{SidebarRailTab, WorkbenchState};
use crate::theme::SagePalette;

use super::AgentSidebar;

const ICON_RAIL_WIDTH_PX: f32 = 48.0;
const MAX_RAIL_HARNESSES: usize = 3;

const RAIL_NAV: [(SidebarRailTab, &str, IconName, &str); 4] = [
    (
        SidebarRailTab::Home,
        "rail-home",
        IconName::LayoutDashboard,
        "Home",
    ),
    (
        SidebarRailTab::Recent,
        "rail-recent",
        IconName::Bot,
        "Recent chats",
    ),
    (
        SidebarRailTab::Projects,
        "rail-projects",
        IconName::Folder,
        "Projects",
    ),
    (
        SidebarRailTab::Archived,
        "rail-archived",
        IconName::Inbox,
        "Archived chats",
    ),
];

fn is_harness_available(harness: &HarnessDefinition) -> bool {
    harness.install_state == "available"
}

fn harness_glyph(harness: &HarnessDefinition) -> String {
    harness
        .name
        .chars()
        .find(|ch| !ch.is_whitespace())
        .map(|ch| ch.to_ascii_uppercase().to_string())
        .unwrap_or_else(|| "H".to_owned())
}

pub(super) fn render_icon_rail(
    state: &Entity<WorkbenchState>,
    sidebar: &Entity<AgentSidebar>,
    active_tab: SidebarRailTab,
    harnesses: &[HarnessDefinition],
    palette: SagePalette,
) -> impl IntoElement {
    let mut rail = v_flex()
        .w(px(ICON_RAIL_WIDTH_PX))
        .flex_shrink_0()
        .h_full()
        .items_center()
        .gap(px(4.0))
        .pt(px(6.0))
        .pb(px(10.0))
        .bg(palette.window);

    for (tab, id, icon, label) in RAIL_NAV {
        let active = active_tab == tab;
        let st = state.clone();
        let sb = sidebar.clone();
        rail = rail.child(
            Button::new(id)
                .ghost()
                .small()
                .compact()
                .w(px(32.0))
                .h(px(32.0))
                .rounded(px(8.0))
                .icon(icon)
                .selected(active)
                .tooltip(label)
                .when(active, |b| {
                    b.bg(palette.fill_soft).text_color(palette.text_primary)
                })
                .when(!active, |b| b.text_color(palette.text_muted))
                .on_click(move |_, _, cx| {
                    st.update(cx, |s, cx| {
                        s.sidebar_rail_tab = tab;
                        s.sidebar_collapsed = false;
                        cx.notify();
                    });
                    sb.update(cx, |this, cx| this.clear_transient(cx));
                }),
        );
    }

    rail = rail
        .child(
            div()
                .w(px(20.0))
                .h(px(1.0))
                .my(px(6.0))
                .bg(palette.hairline_strong),
        )
        .child(div().flex_1());

    for harness in harnesses.iter().take(MAX_RAIL_HARNESSES) {
        let color = brand_color(harness.brand, &palette);
        rail = rail.child(harness_ring(state.clone(), harness, color, palette));
    }

    let local_st = state.clone();
    let settings_st = state.clone();
    rail.child(
        Button::new("rail-local-machine")
            .ghost()
            .xsmall()
            .compact()
            .w(px(32.0))
            .h(px(32.0))
            .rounded(px(8.0))
            .icon(IconName::SquareTerminal)
            .text_color(palette.text_muted)
            .tooltip("This machine · Running locally")
            .on_click(move |_, _, cx| {
                local_st.update(cx, |s, cx| {
                    s.push_toast("This machine · Running locally", false);
                    cx.notify();
                });
            }),
    )
    .child(
        Button::new("rail-settings")
            .ghost()
            .xsmall()
            .compact()
            .w(px(34.0))
            .h(px(34.0))
            .rounded(px(8.0))
            .icon(IconName::Settings)
            .text_color(palette.text_secondary)
            .tooltip("Settings (Ctrl+,)")
            .on_click(move |_, _, cx| {
                settings_st.update(cx, |s, cx| s.open_settings(cx));
            }),
    )
}

fn harness_ring(
    state: Entity<WorkbenchState>,
    harness: &HarnessDefinition,
    color: Hsla,
    palette: SagePalette,
) -> impl IntoElement {
    let available = is_harness_available(harness);
    let ring = if available {
        color
    } else {
        palette.hairline_strong
    };
    let tint = if available { color } else { palette.text_dim };
    let dot = if available {
        color
    } else {
        palette.text_disabled
    };
    let name = harness.name.clone();
    let glyph = harness_glyph(harness);
    let status_label = if available {
        "available"
    } else {
        "not installed"
    };

    div()
        .id(SharedString::from(format!("rail-harness-{}", harness.id)))
        .size(px(34.0))
        .rounded(px(8.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(palette.row_hover))
        .on_click(move |_, _, cx| {
            let toast = format!("{name} · {status_label}");
            state.update(cx, |s, cx| {
                s.push_toast(toast, false);
                s.open_settings(cx);
            });
        })
        .child(
            div()
                .relative()
                .size(px(24.0))
                .rounded_full()
                .border_2()
                .border_color(ring)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tint)
                        .child(glyph),
                )
                .child(
                    div()
                        .absolute()
                        .bottom(px(-1.0))
                        .right(px(-1.0))
                        .size(px(6.0))
                        .rounded_full()
                        .bg(dot),
                ),
        )
}
