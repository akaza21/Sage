//! Finalized `48px` Left Icon Rail:
//! Home (`House`), Recent (`chrome/history.svg`), Projects (`FolderOpen`),
//! Archived (`Archive`), divider, Spaces dock + pinned apps, flex spacer,
//! **3 individual ungrouped split-arc dual-limit provider rings** (`Codex`,
//! `Claude`, `Antigravity` — NO outer grey pill!) above `Laptop` (`<Device>`)
//! and `Settings`.

use gpui::{
    Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div, hsla,
    prelude::FluentBuilder as _, px, rgb, svg,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_service::ProviderUsageSummaryDto;
use sage_domain::harness::{HarnessBrand, HarnessDefinition};
use sage_workbench_store::PinnedAppRecord;

use crate::agent::brand_color;
use crate::state::{ActiveOverlay, RightPaneLens, SettingsSection, SidebarRailTab, WorkbenchState};
use crate::theme::{
    SagePalette, harness_brand_icon, split_ring_bot_svg_path, split_ring_top_svg_path,
    split_ring_track_svg_path,
};

use super::AgentSidebar;
use super::menus::SidebarPopover;
use super::usage_popover::build_provider_quota_view;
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

/// Fixed finalized order of the 3 individual split-arc dual-limit provider rings above `Laptop`.
const QUOTA_RING_BRANDS: [HarnessBrand; 3] = [
    HarnessBrand::Codex,
    HarnessBrand::Claude,
    HarnessBrand::Antigravity,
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
    Button::new(id)
        .ghost()
        .compact()
        .p_0()
        .size(px(32.0))
        .rounded(px(8.0))
        .when(active, |b| b.bg(palette.row_selected))
        .labeled(tip)
        .child(icon.text_color(color))
}

pub(super) struct RailProps<'a> {
    pub active_tab: SidebarRailTab,
    pub harnesses: &'a [HarnessDefinition],
    pub pinned_apps: &'a [PinnedAppRecord],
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

    for app in props.pinned_apps.iter().take(3) {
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
        let tip: SharedString = format!("{} · {}", app.title, app.url).into();
        rail = rail.child(
            Button::new(SharedString::from(format!("rail-app-{}", app.id)))
                .ghost()
                .compact()
                .p_0()
                .size(px(30.0))
                .rounded(px(8.0))
                .bg(palette.row_hover)
                .border_1()
                .border_color(palette.hairline)
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_secondary)
                .labeled(tip)
                .child(initial)
                .on_click(move |_, _, cx| {
                    let target = app_url.clone();
                    app_st.update(cx, |s, cx| {
                        if s.overlay == Some(ActiveOverlay::SettingsModal) {
                            s.overlay = None;
                        }
                        s.open_or_focus_browser_url(target, cx);
                    });
                }),
        );
    }

    rail = rail.child(div().flex_1());

    // Individual ungrouped 26px split-arc dual-limit provider rings (NO outer grey container!).
    for brand in QUOTA_RING_BRANDS {
        let qv =
            build_provider_quota_view(brand, props.harnesses, props.provider_usage, props.now_ms);
        let active = props.open_usage_brand == Some(brand);
        rail = rail.child(render_split_quota_ring(
            sidebar.clone(),
            brand,
            qv.five_hr_used,
            qv.weekly_used,
            qv.available,
            active,
            palette,
        ));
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

fn render_split_quota_ring(
    sidebar: Entity<AgentSidebar>,
    brand: HarnessBrand,
    five_hr_used: Option<u8>,
    weekly_used: Option<u8>,
    available: bool,
    active: bool,
    palette: SagePalette,
) -> impl IntoElement {
    let tag = match brand {
        HarnessBrand::Codex => "codex",
        HarnessBrand::Claude => "claude",
        HarnessBrand::Antigravity => "antigravity",
        _ => "other",
    };
    let logo_tint = brand_color(Some(brand), &palette);
    let track_color: Hsla = if palette.is_dark {
        hsla(0.0, 0.0, 1.0, 0.20)
    } else {
        hsla(240.0 / 360.0, 0.05, 0.18, 0.22)
    };
    let ok_stroke: Hsla = if palette.is_dark {
        rgb(0xe4e4e7).into()
    } else {
        rgb(0x27272a).into()
    };
    let top_layer = five_hr_used.filter(|&u| u < 100).map(|u| {
        let color = if 100u8.saturating_sub(u) <= 20 {
            palette.warning
        } else {
            ok_stroke
        };
        (split_ring_top_svg_path(u), color)
    });
    let bot_layer = weekly_used.filter(|&u| u < 100).map(|u| {
        let color = if 100u8.saturating_sub(u) <= 20 {
            palette.warning
        } else {
            ok_stroke
        };
        (split_ring_bot_svg_path(u), color)
    });
    let click_sb = sidebar.clone();
    let hover_sb = sidebar;

    div()
        .id(SharedString::from(format!("rail-quota-{tag}")))
        .size(px(30.0))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(active, |d| d.bg(palette.row_hover))
        .hover(move |s| s.bg(palette.row_hover))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_hover(move |hovered: &bool, _, cx| {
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
                if crate::popover::PopoverDismissRegistry::should_open_on_toggle(
                    &id, pinned, win, cx,
                ) {
                    this.dismissed_hover_brand = None;
                    this.set_popover(Some(SidebarPopover::ProviderUsage { brand }), win, cx);
                    let snap = this.state.read(cx);
                    if let Some(hid) = snap
                        .harnesses
                        .iter()
                        .find(|h| h.brand == Some(brand))
                        .map(|h| h.id.clone())
                    {
                        snap.runtime.spawn_quota_probe_with_trigger(
                            sage_acp_service::QuotaProbeTrigger::OnDemand { harness_id: hid },
                        );
                    }
                } else {
                    this.hovered_usage_brand = None;
                    this.dismissed_hover_brand = Some(brand);
                    this.set_popover(None, win, cx);
                }
            });
        })
        .child(
            div()
                .relative()
                .size(px(26.0))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    svg()
                        .path(split_ring_track_svg_path())
                        .size(px(26.0))
                        .text_color(track_color),
                )
                .when_some(top_layer, |d, (path, color)| {
                    d.child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(svg().path(path).size(px(26.0)).text_color(color)),
                    )
                })
                .when_some(bot_layer, |d, (path, color)| {
                    d.child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(svg().path(path).size(px(26.0)).text_color(color)),
                    )
                })
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(!available, |d| d.opacity(0.62))
                        .child(harness_brand_icon(Some(brand), 13.0, logo_tint)),
                ),
        )
}
