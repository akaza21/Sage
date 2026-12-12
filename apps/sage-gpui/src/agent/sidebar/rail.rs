//! Exact `48px` Left Icon Rail (`ref_01_agent_home.png`):
//! Home (`House`), Recent (`chrome/history.svg`), Projects (`FolderOpen`),
//! Archived (`Archive`), `22×1px` divider, Spaces dock (`LayoutGrid` + up to 3
//! pinned apps), 3 `26×26` harness rings, Local machine (`Laptop`), `Settings`.

use gpui::{
    Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Selectable as _, Sizable as _, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::harness::{HarnessBrand, HarnessDefinition};
use sage_workbench_store::PinnedAppRecord;

use crate::agent::brand_color;
use crate::state::{RightPaneLens, SidebarRailTab, WorkbenchState};
use crate::theme::{SagePalette, harness_brand_icon};

use super::AgentSidebar;

enum RailIcon {
    Asset(AssetIcon),
    Svg(&'static str),
}

const RAIL_NAV: [(SidebarRailTab, &str, RailIcon, &str); 4] = [
    (
        SidebarRailTab::Home,
        "rail-home",
        RailIcon::Asset(AssetIcon::House),
        "Home",
    ),
    (
        SidebarRailTab::Recent,
        "rail-recent",
        RailIcon::Svg("chrome/history.svg"),
        "Recent chats",
    ),
    (
        SidebarRailTab::Projects,
        "rail-projects",
        RailIcon::Asset(AssetIcon::FolderOpen),
        "Projects",
    ),
    (
        SidebarRailTab::Archived,
        "rail-archived",
        RailIcon::Asset(AssetIcon::Archive),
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
        .rounded(px(10.0))
        .icon(icon)
        .text_color(color)
        .tooltip(tip)
}

pub(super) fn render_icon_rail(
    state: &Entity<WorkbenchState>,
    sidebar: &Entity<AgentSidebar>,
    active_tab: SidebarRailTab,
    harnesses: &[HarnessDefinition],
    pinned_apps: &[PinnedAppRecord],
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
        let icon_el = match icon {
            RailIcon::Asset(asset) => Icon::new(asset).size(px(18.0)),
            RailIcon::Svg(path) => Icon::empty().path(path).size(px(18.0)),
        };
        rail = rail.child(
            rail_btn(id, icon_el, color, label)
                .selected(active)
                .when(active, |b| {
                    b.bg(palette.fill_soft)
                        .border_1()
                        .border_color(palette.hairline_strong)
                })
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

    let spaces_st = state.clone();
    rail = rail
        .child(
            div()
                .w(px(22.0))
                .h(px(1.0))
                .my(px(4.0))
                .bg(palette.hairline_strong),
        )
        .child(
            rail_btn(
                "rail-spaces",
                Icon::new(AssetIcon::LayoutGrid).size(px(18.0)),
                palette.text_muted,
                "Spaces · Preview & pinned apps",
            )
            .on_click(move |_, _, cx| {
                spaces_st.update(cx, |s, cx| {
                    s.right_pane_lens = RightPaneLens::NewTab;
                    s.set_right_pane(true, s.right_pane_expanded, cx);
                    cx.notify();
                });
            }),
        );

    for app in pinned_apps.iter().take(3) {
        let app_st = state.clone();
        let app_url = app.url.clone();
        let initial = app
            .title
            .trim()
            .chars()
            .next()
            .unwrap_or('A')
            .to_ascii_uppercase()
            .to_string();
        let tip = format!("{} · {}", app.title, app.url);
        rail = rail.child(
            Button::new(SharedString::from(format!("rail-app-{}", app.id)))
                .ghost()
                .small()
                .compact()
                .size(px(30.0))
                .rounded(px(8.0))
                .bg(palette.row_hover)
                .border_1()
                .border_color(palette.hairline)
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_secondary)
                .tooltip(tip)
                .label(initial)
                .on_click(move |_, _, cx| {
                    let target = app_url.clone();
                    app_st.update(cx, |s, cx| s.open_preview_url(target, cx));
                }),
        );
    }

    rail = rail.child(div().flex_1());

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
    let (ring, tint) = if available {
        (color, color)
    } else {
        (palette.hairline_strong, palette.text_dim)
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
        .rounded(px(10.0))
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
                .size(px(26.0))
                .rounded_full()
                .border_2()
                .border_color(ring)
                .flex()
                .items_center()
                .justify_center()
                .child(harness_brand_icon(harness.brand, 12.0, tint)),
        )
}
