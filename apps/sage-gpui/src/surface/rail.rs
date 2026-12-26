use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, transparent_black,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::time::now_millis;
use sage_domain::harness::HarnessBrand;

use super::apps::{app_name, load_app_early, open_app_in_agent};
use super::host_popover::{
    host_icon_for, host_status_dot, host_status_dot_color, host_status_label,
    render_rail_host_popover,
};
use super::quota_ring::{
    QUOTA_RING_BRANDS, probe_quota, quota_card_bottom, render_quota_card, render_quota_ring,
};
use super::{FRAME_PAD_PX, MAX_RAIL_PINS, SurfaceView, rail_width};
use crate::popover::{PopoverDismissRegistry, render_anchored_popover};
use crate::shell::{OpenSettings, with_keys};
use crate::state::SurfacePage;
use crate::theme::SagePalette;
use crate::ui::Labeled as _;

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
    let button = Button::new(id)
        .ghost()
        .compact()
        .p_0()
        .size(px(32.0))
        .rounded(px(8.0))
        .when(active, |button| button.bg(palette.row_selected))
        .child(icon.size(px(16.0)).text_color(icon_color))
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

fn inbox_count(count: usize, palette: &SagePalette) -> Div {
    div()
        .debug_selector(|| "surface-rail-now-count".to_owned())
        .flex_shrink_0()
        .px(px(6.0))
        .rounded(px(5.0))
        .bg(palette.row_selected)
        .text_size(px(11.0))
        .line_height(px(18.0))
        .text_color(palette.warning)
        .child(count.to_string())
}

fn pin_row(id: String, icon: Icon, title: &str, palette: SagePalette) -> Button {
    let (id, title) = (SharedString::from(id), SharedString::from(title.to_owned()));
    let selector = id.clone();
    Button::new(id)
        .ghost()
        .compact()
        .p_0()
        .debug_selector(move || selector.to_string())
        .w_full()
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(8.0))
        .labeled(title.clone())
        .child(icon.size(px(14.0)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .pl(px(2.0))
                .truncate()
                .text_size(px(12.5))
                .text_color(palette.text_primary)
                .child(title),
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
        let active_host = snap.active_host_id();
        let device_name = snap.host_display_name(&active_host);
        let host_dot = host_status_dot_color(snap, &active_host, &palette);
        let host_status = host_status_label(snap, &active_host);
        let host_icon = host_icon_for(&active_host);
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
        let in_inbox = self.last_sig.as_ref().map_or(0, |sig| sig.in_inbox);
        let items = page_items().map(|(page, id, icon, label)| {
            let active =
                page == current || (page, current) == (SurfacePage::Recents, SurfacePage::Archive);
            let count = (page == SurfacePage::Now && open && in_inbox > 0).then_some(in_inbox);
            rail_item(id, icon, label, label, active, open, palette)
                .when_some(count, |item, count| {
                    item.accessibility_label(format!("{label}, {count} waiting"))
                        .child(inbox_count(count, &palette))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |s, cx| s.open_surface_page(page, cx));
                }))
        });
        let device_tip = format!("{device_name} · {host_status} (click to switch host)");

        v_flex()
            .w(px(rail_width(open)))
            .flex_shrink_0()
            .h_full()
            .px(px(8.0))
            .gap(px(4.0))
            .pt(px(6.0))
            .pb(px(10.0))
            .children(items)
            .map(|rail| {
                if open {
                    rail.child(self.render_pins(palette, cx))
                } else {
                    rail.child(div().flex_1())
                }
            })
            .children(rings)
            .child(div().h(px(4.0)))
            .child(
                rail_item(
                    "surface-rail-device",
                    Icon::new(host_icon),
                    device_name,
                    device_tip,
                    self.host_popover_open,
                    open,
                    palette,
                )
                .when(open, |btn| btn.child(host_status_dot(host_dot)))
                .on_click(cx.listener(|this, _, window, cx| {
                    let was_open = this.host_popover_open;
                    let opens = PopoverDismissRegistry::should_open_on_toggle(
                        "surface-pop-host",
                        was_open,
                        window,
                        cx,
                    );
                    this.host_popover_open = opens;
                    if opens {
                        this.open_usage = None;
                    }
                    cx.notify();
                })),
            )
            .child(
                rail_item(
                    "surface-rail-settings",
                    Icon::new(IconName::Settings),
                    "Settings",
                    with_keys("Settings", &OpenSettings, cx),
                    current == SurfacePage::Settings,
                    open,
                    palette,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |s, cx| s.open_settings(cx));
                })),
            )
    }

    fn render_pins(&self, palette: SagePalette, cx: &Context<Self>) -> impl IntoElement + use<> {
        let pins = self.last_sig.iter().flat_map(|sig| &sig.pins);
        let threads: Vec<_> = pins
            .map(|pin| {
                let (project_id, chat_id) = (pin.project_id.clone(), pin.id.clone());
                let icon = pin.status.map_or_else(
                    || Icon::new(AssetIcon::MessageSquare),
                    |status| status.icon(&palette),
                );
                pin_row(
                    format!("surface-rail-pin-{chat_id}"),
                    icon,
                    &pin.title,
                    palette,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |state, cx| {
                        state.open_chat_in_agent(&project_id, chat_id.clone(), cx);
                    });
                }))
                .into_any_element()
            })
            .collect();
        let apps = self.apps.read(cx).apps.iter().take(MAX_RAIL_PINS);
        let apps: Vec<_> = apps
            .map(|app| {
                let (state, app) = (self.state.clone(), app.clone());
                let icon = Icon::new(AssetIcon::Globe).text_color(palette.text_muted);
                let id = format!("surface-rail-pin-{}", app.id);
                div()
                    .id(SharedString::from(format!("{id}-hover")))
                    .on_hover(load_app_early(&self.state, &app))
                    .child(
                        pin_row(id, icon, &app_name(&app), palette)
                            .on_click(move |_, _, cx| open_app_in_agent(&state, &app, cx)),
                    )
                    .into_any_element()
            })
            .collect();
        v_flex()
            .id("surface-rail-pins")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .children(
                [("Pinned threads", threads), ("Pinned apps", apps)]
                    .into_iter()
                    .filter(|(_, rows)| !rows.is_empty())
                    .map(|(title, rows)| {
                        v_flex()
                            .flex_shrink_0()
                            .child(
                                div()
                                    .pt(px(20.0))
                                    .pb(px(6.0))
                                    .px(px(8.0))
                                    .text_size(px(11.0))
                                    .text_color(palette.text_muted)
                                    .child(title),
                            )
                            .children(rows)
                    }),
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

    pub(super) fn render_host_popover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let rail_px = rail_width(self.state.read(cx).surface_prefs.show_labels);
        render_rail_host_popover(
            &self.state,
            self.host_popover_open,
            rail_px,
            FRAME_PAD_PX,
            |this: &mut Self, open| this.host_popover_open = open,
            cx,
        )
    }
}
