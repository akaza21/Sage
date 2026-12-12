//! `48px` Left Icon Rail (`S01`, `S15`) with curated harness status rings.

use gpui::{
    Entity, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Selectable as _, Sizable as _, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::harness::{HarnessBrand, HarnessDefinition};

use crate::agent::brand_color;
use crate::state::{SidebarRailTab, WorkbenchState};
use crate::theme::{SagePalette, harness_brand_icon};

use super::AgentSidebar;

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

fn select_rail_harnesses(harnesses: &[HarnessDefinition]) -> Vec<&HarnessDefinition> {
    const PRIORITY: [HarnessBrand; 4] = [
        HarnessBrand::Claude,
        HarnessBrand::Codex,
        HarnessBrand::Antigravity,
        HarnessBrand::Pi,
    ];
    let mut picked: Vec<&HarnessDefinition> = PRIORITY
        .iter()
        .filter_map(|&b| harnesses.iter().find(|h| h.brand == Some(b)))
        .take(3)
        .collect();
    for h in harnesses {
        if picked.len() >= 3 {
            break;
        }
        if !picked.iter().any(|p| p.id == h.id) {
            picked.push(h);
        }
    }
    picked
}

fn rail_btn(id: &'static str, icon: Icon, color: Hsla, tip: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .compact()
        .size(px(34.0))
        .rounded(px(8.0))
        .icon(icon)
        .text_color(color)
        .tooltip(tip)
}

pub(super) fn render_icon_rail(
    state: &Entity<WorkbenchState>,
    sidebar: &Entity<AgentSidebar>,
    active_tab: SidebarRailTab,
    harnesses: &[HarnessDefinition],
    palette: SagePalette,
) -> impl IntoElement {
    let mut rail = v_flex()
        .w(px(48.0))
        .flex_shrink_0()
        .h_full()
        .items_center()
        .gap(px(4.0))
        .pt(px(6.0))
        .pb(px(10.0))
        .bg(palette.window);

    for (tab, id, icon, label) in RAIL_NAV {
        let active = active_tab == tab;
        let (st, sb) = (state.clone(), sidebar.clone());
        let color = if active {
            palette.text_primary
        } else {
            palette.text_muted
        };
        rail = rail.child(
            rail_btn(id, Icon::new(icon).size(px(17.0)), color, label)
                .selected(active)
                .when(active, |b| b.bg(palette.fill_soft))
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

    for harness in select_rail_harnesses(harnesses) {
        let color = brand_color(harness.brand, &palette);
        rail = rail.child(harness_ring(state.clone(), harness, color, palette));
    }

    let (local_st, settings_st) = (state.clone(), state.clone());
    rail.child(
        rail_btn(
            "rail-local-machine",
            Icon::new(AssetIcon::Laptop).size(px(17.0)),
            palette.text_muted,
            "This machine · Running locally",
        )
        .on_click(move |_, _, cx| {
            local_st.update(cx, |s, cx| {
                s.push_toast("This machine · Running locally", false);
                cx.notify();
            });
        }),
    )
    .child(
        rail_btn(
            "rail-settings",
            Icon::new(IconName::Settings).size(px(18.0)),
            palette.text_secondary,
            "Settings (Ctrl+,)",
        )
        .on_click(move |_, _, cx| settings_st.update(cx, |s, cx| s.open_settings(cx))),
    )
}

fn harness_ring(
    state: Entity<WorkbenchState>,
    harness: &HarnessDefinition,
    color: Hsla,
    palette: SagePalette,
) -> impl IntoElement {
    let available = harness.install_state == "available";
    let (ring, tint, dot) = if available {
        (color, color, color)
    } else {
        (
            palette.hairline_strong,
            palette.text_dim,
            palette.text_disabled,
        )
    };
    let status = match harness.install_state.as_str() {
        "available" => "available",
        "detecting" => "detecting",
        "unavailable" => "unavailable",
        _ => "not installed",
    };
    let toast = format!("{} · {status}", harness.name);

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
            let msg = toast.clone();
            state.update(cx, |s, cx| {
                s.push_toast(msg, false);
                s.open_settings(cx);
            });
        })
        .child(
            div()
                .relative()
                .size(px(26.0))
                .rounded_full()
                .border_2()
                .border_color(ring)
                .flex()
                .items_center()
                .justify_center()
                .child(harness_brand_icon(harness.brand, 14.0, tint))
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
