use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px, transparent_black,
};
use gpui_component::button::Button;
use gpui_component::{Icon, IconName, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::time::now_millis;
use sage_domain::harness::HarnessBrand;

use super::{FRAME_PAD_PX, SurfaceView};
use crate::agent::{
    QUOTA_RING_BRANDS, probe_quota, quota_card_bottom, rail_button_shell, render_quota_card,
    render_quota_ring,
};
use crate::popover::{PopoverDismissRegistry, render_anchored_popover};
use crate::state::{SettingsSection, SurfacePage};
use crate::theme::SagePalette;
use crate::ui::Labeled as _;

const RAIL_CLOSED_PX: f32 = 56.0;
const RAIL_OPEN_PX: f32 = 228.0;

pub(super) const fn rail_width(open: bool) -> f32 {
    if open { RAIL_OPEN_PX } else { RAIL_CLOSED_PX }
}

fn page_items() -> [(SurfacePage, &'static str, Icon, &'static str); 5] {
    [
        (
            SurfacePage::Now,
            "surface-rail-now",
            Icon::new(AssetIcon::House),
            "Now",
        ),
        (
            SurfacePage::Threads,
            "surface-rail-threads",
            Icon::new(AssetIcon::Network),
            "Threads",
        ),
        (
            SurfacePage::Projects,
            "surface-rail-projects",
            Icon::new(AssetIcon::FolderOpen),
            "Projects",
        ),
        (
            SurfacePage::Recents,
            "surface-rail-recents",
            Icon::empty().path("chrome/history.svg"),
            "Recents",
        ),
        (
            SurfacePage::Apps,
            "surface-rail-apps",
            Icon::new(AssetIcon::LayoutGrid),
            "Apps",
        ),
    ]
}

fn rail_item(
    id: &'static str,
    icon: Icon,
    label: impl Into<SharedString>,
    tip: impl Into<SharedString>,
    active: bool,
    open: bool,
    palette: SagePalette,
) -> Button {
    let (icon_color, text_color) = if active {
        (palette.text_primary, palette.text_primary)
    } else if open {
        (palette.text_secondary, palette.text_secondary)
    } else {
        (palette.text_muted, palette.text_secondary)
    };
    let button = rail_button_shell(id, icon.size(px(16.0)), icon_color, active, palette)
        .debug_selector(move || id.to_owned());
    if !open {
        return button.labeled(tip);
    }
    let label = label.into();
    button
        .w_full()
        .px(px(8.0))
        .accessibility_label(label.clone())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .pl(px(2.0))
                .truncate()
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(text_color)
                .child(label),
        )
}

fn usage_popover_id(brand: HarnessBrand) -> String {
    format!("surface-pop-usage-{brand:?}")
}

impl SurfaceView {
    pub(super) fn render_rail(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let snap = self.state.read(cx);
        let (palette, open, current) = (
            snap.palette(),
            snap.surface_prefs.show_labels,
            snap.surface_page,
        );
        let device_name = snap.local_device_name().to_owned();
        let now_ms = now_millis();
        let shown_rings: &[HarnessBrand] = if snap.surface_prefs.usage_rings {
            &QUOTA_RING_BRANDS
        } else {
            &[]
        };
        let rings = shown_rings.iter().copied().map(|brand| {
            render_quota_ring(
                brand,
                &snap.harnesses,
                snap.provider_usage.as_ref(),
                now_ms,
                self.open_usage == Some(brand),
                palette,
            )
            .ml(px(1.0))
            .debug_selector(move || format!("surface-usage-{brand:?}"))
            .labeled(format!("{brand:?} usage"))
            .tab_index(0)
            .border_1()
            .border_color(transparent_black())
            .focus_visible(move |s| s.border_color(palette.accent))
            .on_click(cx.listener(move |this, _, window, cx| {
                let id = usage_popover_id(brand);
                let was_open = this.open_usage == Some(brand);
                let opens =
                    PopoverDismissRegistry::should_open_on_toggle(&id, was_open, window, cx);
                this.open_usage = opens.then_some(brand);
                if opens {
                    probe_quota(brand, this.state.read(cx));
                }
                cx.notify();
            }))
        });
        let items = page_items().map(|(page, id, icon, label)| {
            rail_item(id, icon, label, label, page == current, open, palette).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.state.update(cx, |s, cx| s.open_surface_page(page, cx));
                },
            ))
        });
        let device_tip = format!("{device_name} · Local machine (click to rename)");

        v_flex()
            .w(px(rail_width(open)))
            .flex_shrink_0()
            .h_full()
            .px(px(8.0))
            .gap(px(4.0))
            .pt(px(6.0))
            .pb(px(10.0))
            .children(items)
            .child(div().flex_1())
            .children(rings)
            .child(div().h(px(4.0)))
            .child(
                rail_item(
                    "surface-rail-device",
                    Icon::new(AssetIcon::Laptop),
                    device_name,
                    device_tip,
                    false,
                    open,
                    palette,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |s, cx| {
                        s.open_settings_section(SettingsSection::Appearance, cx);
                    });
                })),
            )
            .child(
                rail_item(
                    "surface-rail-settings",
                    Icon::new(IconName::Settings),
                    "Settings",
                    crate::platform::label("Settings (Cmd+,)", "Settings (Ctrl+,)"),
                    current == SurfacePage::Settings,
                    open,
                    palette,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |s, cx| s.open_settings(cx));
                })),
            )
    }

    pub(super) fn render_usage_popover(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let brand = self.open_usage?;
        let rail_px = rail_width(self.state.read(cx).surface_prefs.show_labels);
        let viewport_h = f32::from(window.viewport_size().height);
        let anchor = div()
            .absolute()
            .bottom(quota_card_bottom(brand, viewport_h) + px(FRAME_PAD_PX))
            .left(px(rail_px + 4.0));
        let view = cx.weak_entity();
        let close = move |cx: &mut App| {
            view.update(cx, |this, cx| {
                let was_open = this.open_usage.take().is_some();
                if was_open {
                    cx.notify();
                }
                was_open
            })
            .unwrap_or(false)
        };
        let close_card = close.clone();
        let on_close = Rc::new(move |cx: &mut App| {
            close_card(cx);
        });
        let card = render_quota_card(brand, &self.state, on_close, cx);
        Some(render_anchored_popover(
            usage_popover_id(brand),
            anchor,
            card,
            close,
            cx,
        ))
    }
}
