//! Finalized `48px` Left Icon Rail:
//! Home (`House`), Recent (`chrome/history.svg`), Projects (`FolderOpen`),
//! Archived (`Archive`), divider, Spaces dock + pinned apps, flex spacer,
//! **3 individual ungrouped split-arc dual-limit provider rings** (`Codex`,
//! `Claude`, `Antigravity` — NO outer grey pill!) above `Laptop` (`<Device>`)
//! and `Settings`.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    App, Div, Entity, FocusHandle, Hsla, IntoElement, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_service::ProviderUsageSummaryDto;
use sage_domain::harness::{HarnessBrand, HarnessDefinition};
use sage_workbench_store::PinnedAppRecord;

use crate::state::{ActiveOverlay, RightPaneLens, SettingsSection, SidebarRailTab, WorkbenchState};
use crate::theme::SagePalette;

use super::AgentSidebar;
use super::menus::SidebarPopover;
use super::quota_ring::{QUOTA_RING_BRANDS, probe_quota, render_quota_ring};
use super::usage_popover::CloseCard;
use crate::ui::Labeled as _;

enum RailIcon {
    Asset(AssetIcon),
    Svg(&'static str),
}

const RAIL_NAV: [(SidebarRailTab, &str, RailIcon, &str); 4] = [
    (
        SidebarRailTab::Home,
        "rail-home",
        RailIcon::Asset(AssetIcon::House),
        "Inbox",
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

/// Optical-size-preserving `32×32` left icon rail button (`rounded(8)`, exact `16px` glyph)
/// using `gpui_component::Button` managed tooltips so hover labels always dismiss on click/leave.
fn rail_btn(
    id: &'static str,
    icon: Icon,
    color: Hsla,
    active: bool,
    tip: impl Into<SharedString>,
    palette: SagePalette,
) -> Button {
    rail_button_shell(id, icon, color, active, palette).labeled(tip)
}

pub(crate) fn rail_button_shell(
    id: &'static str,
    icon: Icon,
    color: Hsla,
    active: bool,
    palette: SagePalette,
) -> Button {
    Button::new(id)
        .ghost()
        .compact()
        .p_0()
        .size(px(32.0))
        .rounded(px(8.0))
        .when(active, |b| b.bg(palette.row_selected))
        .child(icon.text_color(color))
}

pub(super) struct RailProps<'a> {
    pub active_tab: SidebarRailTab,
    pub harnesses: &'a [HarnessDefinition],
    pub pinned_apps: &'a [PinnedAppRecord],
    pub pinned_unpin_focus: &'a HashMap<String, FocusHandle>,
    pub provider_usage: Option<&'a ProviderUsageSummaryDto>,
    pub device_name: &'a str,
    pub open_usage_brand: Option<HarnessBrand>,
    pub now_ms: i64,
}

pub(super) fn render_icon_rail(
    state: &Entity<WorkbenchState>,
    sidebar: &Entity<AgentSidebar>,
    props: &RailProps<'_>,
    palette: SagePalette,
    window: &Window,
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
        let active = props.active_tab == tab;
        let (st, sb) = (state.clone(), sidebar.clone());
        let color = if active {
            palette.text_primary
        } else {
            palette.text_muted
        };
        let icon_el = match icon {
            RailIcon::Asset(asset) => Icon::new(asset).size(px(16.0)),
            RailIcon::Svg(path) => Icon::empty().path(path).size(px(16.0)),
        };
        rail = rail.child(
            rail_btn(id, icon_el, color, active, label, palette).on_click(move |_, _, cx| {
                st.update(cx, |s, cx| s.set_sidebar_rail_tab(tab, cx));
                sb.update(cx, |this, cx| this.clear_transient(cx));
            }),
        );
    }

    let spaces_st = state.clone();
    rail = rail
        .child(
            div()
                .w(px(20.0))
                .h(px(1.0))
                .my(px(4.0))
                .bg(palette.hairline_strong),
        )
        .child(
            rail_btn(
                "rail-spaces",
                Icon::new(AssetIcon::LayoutGrid).size(px(16.0)),
                palette.text_muted,
                false,
                "Spaces · Preview & pinned apps",
                palette,
            )
            .on_click(move |_, _, cx| {
                spaces_st.update(cx, |s, cx| {
                    if s.overlay == Some(ActiveOverlay::SettingsModal) {
                        s.overlay = None;
                    }
                    s.open_right_pane_lens(RightPaneLens::NewTab, cx);
                });
            }),
        );

    rail = rail.children(super::rail_pinned::render_rail_pinned_apps(
        state,
        props.pinned_apps,
        props.pinned_unpin_focus,
        palette,
        window,
    ));

    rail = rail.child(div().flex_1());

    // Individual ungrouped 26px split-arc dual-limit provider rings (NO outer grey container!).
    for brand in QUOTA_RING_BRANDS {
        let active = props.open_usage_brand == Some(brand);
        let ring = render_quota_ring(
            brand,
            props.harnesses,
            props.provider_usage,
            props.now_ms,
            active,
            palette,
        );
        rail = rail.child(with_quota_popover(ring, sidebar.clone(), brand));
    }

    let (local_st, settings_st) = (state.clone(), state.clone());
    let device_tip = format!("{} · Local machine (click to rename)", props.device_name);
    rail.child(div().h(px(4.0)))
        .child(
            rail_btn(
                "rail-local-machine",
                Icon::new(AssetIcon::Laptop).size(px(16.0)),
                palette.text_muted,
                false,
                device_tip,
                palette,
            )
            .on_click(move |_, _, cx| {
                local_st.update(cx, |s, cx| {
                    s.open_settings_section(SettingsSection::Appearance, cx);
                });
            }),
        )
        .child(
            rail_btn(
                "rail-settings",
                Icon::new(IconName::Settings).size(px(16.0)),
                palette.text_muted,
                false,
                crate::platform::label("Settings (Cmd+,)", "Settings (Ctrl+,)"),
                palette,
            )
            .on_click(move |_, _, cx| {
                settings_st.update(cx, |s, cx| {
                    if s.overlay == Some(ActiveOverlay::SettingsModal) {
                        s.overlay = None;
                        cx.notify();
                    } else {
                        s.open_settings(cx);
                    }
                });
            }),
        )
}

fn with_quota_popover(
    ring: Stateful<Div>,
    sidebar: Entity<AgentSidebar>,
    brand: HarnessBrand,
) -> impl IntoElement {
    let click_sb = sidebar.clone();
    let hover_sb = sidebar;
    ring.on_hover(move |hovered: &bool, _, cx| {
        hover_sb.update(cx, |this, cx| {
            if *hovered {
                if this.dismissed_hover_brand != Some(brand)
                    && this.hovered_usage_brand != Some(brand)
                {
                    this.hovered_usage_brand = Some(brand);
                    cx.notify();
                }
            } else {
                let mut changed = false;
                if this.hovered_usage_brand == Some(brand) {
                    this.hovered_usage_brand = None;
                    changed = true;
                }
                if this.dismissed_hover_brand == Some(brand) {
                    this.dismissed_hover_brand = None;
                    changed = true;
                }
                if changed {
                    cx.notify();
                }
            }
        });
    })
    .on_click(move |_, win, cx| {
        click_sb.update(cx, |this, cx| {
            this.state.update(cx, |s, cx| {
                if s.overlay == Some(ActiveOverlay::SettingsModal) {
                    s.overlay = None;
                    cx.notify();
                }
            });
            let pinned = matches!(
                this.open_popover,
                Some(SidebarPopover::ProviderUsage { brand: b }) if b == brand
            );
            let id = super::menus::sidebar_popover_id(&SidebarPopover::ProviderUsage { brand });
            if crate::popover::PopoverDismissRegistry::should_open_on_toggle(&id, pinned, win, cx) {
                this.dismissed_hover_brand = None;
                this.set_popover(Some(SidebarPopover::ProviderUsage { brand }), win, cx);
                probe_quota(brand, this.state.read(cx));
            } else {
                this.hovered_usage_brand = None;
                this.dismissed_hover_brand = Some(brand);
                this.set_popover(None, win, cx);
            }
        });
    })
}

pub(super) fn close_quota_card(sidebar: &Entity<AgentSidebar>) -> CloseCard {
    let sidebar = sidebar.clone();
    Rc::new(move |cx: &mut App| {
        sidebar.update(cx, |this, cx| {
            this.hovered_usage_brand = None;
            this.close_popover(cx);
        });
    })
}
