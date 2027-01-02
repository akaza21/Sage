use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::apps::{app_name, load_app_early, open_app_in_agent};
use super::host_popover::render_rail_host_popover;
use super::provider_usage::provider_usage;
use super::quota_ring::{
    QUOTA_RING_BRANDS, quota_card_bottom, render_quota_ring, render_usage_card, toggle_usage_card,
};
use super::{FRAME_PAD_PX, MAX_RAIL_PINS, SurfaceView};
use sage_gpui_core::popover::PopoverDismissRegistry;
use sage_gpui_core::state::SurfacePage;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{ComputerStatus, Labeled as _, host_icon_for, status_mark, words};

const USAGE_NUMBERS_MIN_PX: f32 = 200.0;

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
            words(13.0, text_color, label)
                .flex_1()
                .min_w_0()
                .pl(px(2.0))
                .truncate()
                .font_weight(FontWeight::MEDIUM),
        )
}

fn inbox_count(count: usize, palette: &SagePalette) -> Div {
    words(11.0, palette.warning, count.to_string())
        .debug_selector(|| "surface-rail-now-count".to_owned())
        .flex_shrink_0()
        .px(px(6.0))
        .rounded(px(5.0))
        .bg(palette.row_selected)
        .line_height(ui_px(18.0))
}

fn pin_row(id: String, icon: impl IntoElement, title: &str, palette: SagePalette) -> Button {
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
        .child(icon)
        .child(
            words(12.5, palette.text_primary, title)
                .flex_1()
                .min_w_0()
                .pl(px(2.0))
                .truncate(),
        )
}

impl SurfaceView {
    fn render_usage_section(
        &self,
        open: bool,
        rail_w: f32,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let snap = self.state.read(cx);
        if !snap.surface_prefs.usage_rings {
            return None;
        }
        let with_numbers = open && rail_w >= USAGE_NUMBERS_MIN_PX;
        let rings = QUOTA_RING_BRANDS.into_iter().map(|brand| {
            let active = self.open_usage == Some(brand);
            render_quota_ring(&provider_usage(brand, snap), with_numbers, active, palette)
                .when(!open, |ring| ring.ml(px(1.0)))
                .debug_selector(move || format!("surface-usage-{brand:?}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    toggle_usage_card(&mut this.open_usage, brand, &this.state, window, cx);
                    if this.open_usage.is_some() {
                        this.host_popover_open = false;
                    }
                    cx.notify();
                }))
        });
        if !open {
            return Some(
                v_flex()
                    .debug_selector(|| "surface-rail-usage-stack".to_owned())
                    .flex_shrink_0()
                    .gap(px(4.0))
                    .children(rings)
                    .into_any_element(),
            );
        }
        Some(
            v_flex()
                .debug_selector(|| "surface-rail-usage-strip".to_owned())
                .flex_shrink_0()
                .pt(px(7.0))
                .pb(px(4.0))
                .gap(px(3.0))
                .border_t_1()
                .border_color(palette.hairline)
                .child(
                    h_flex()
                        .px(px(4.0))
                        .text_size(ui_px(11.0))
                        .text_color(palette.text_muted)
                        .child("Usage left"),
                )
                .child(
                    h_flex()
                        .when(with_numbers, |row| {
                            row.debug_selector(|| "surface-rail-usage-numbers".to_owned())
                        })
                        .flex_wrap()
                        .gap(px(if with_numbers { 2.0 } else { 6.0 }))
                        .children(rings),
                )
                .into_any_element(),
        )
    }

    pub(super) fn render_rail(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let open = self.effective_rail_open(cx);
        let rail_w = self.effective_rail_width(cx);
        let snap = self.state.read(cx);
        let (palette, current) = (snap.palette(), snap.surface_page);
        let active_host = snap.active_host_id();
        let device_name = snap.host_display_name(&active_host);
        let host_status = ComputerStatus::of_host(snap, &active_host, &palette);
        let host_icon = host_icon_for(&active_host);
        let usage_section = self.render_usage_section(open, rail_w, palette, cx);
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
                    this.give_keyboard_to_list(page, cx);
                }))
        });
        let device_tip = format!(
            "{device_name} · {} (click to switch host)",
            host_status.words
        );

        v_flex()
            .debug_selector(|| "surface-rail".to_owned())
            .w(px(rail_w))
            .flex_shrink_0()
            .h_full()
            .pl(px(8.0))
            .pr(px(if open { 2.0 } else { 8.0 }))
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
            .children(usage_section)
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
                .when(open, |btn| {
                    btn.child(host_status.mark("surface-rail-device-status"))
                })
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
    }

    fn render_pins(&self, palette: SagePalette, cx: &Context<Self>) -> impl IntoElement + use<> {
        let pins = self.last_sig.iter().flat_map(|sig| &sig.pins);
        let threads: Vec<_> = pins
            .map(|pin| {
                let (project_id, chat_id) = (pin.project_id.clone(), pin.id.clone());
                let icon = match pin.status {
                    Some(status) => status_mark(status, &palette),
                    None => Icon::new(AssetIcon::MessageSquare)
                        .size(px(14.0))
                        .into_any_element(),
                };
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
                        pin_row(id, icon.size(px(14.0)), &app_name(&app), palette)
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
                                words(11.0, palette.text_muted, title)
                                    .pt(px(20.0))
                                    .pb(px(6.0))
                                    .px(px(8.0)),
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
        let open = self.effective_rail_open(cx);
        let rail_px = self.effective_rail_width(cx);
        let viewport_h = f32::from(window.viewport_size().height);
        let bottom = if open {
            px(56.0 + FRAME_PAD_PX)
        } else {
            quota_card_bottom(brand, viewport_h) + px(FRAME_PAD_PX)
        };
        let anchor = div().absolute().bottom(bottom).left(px(rail_px + 8.0));
        Some(render_usage_card(
            brand,
            &self.state,
            anchor,
            |this| &mut this.open_usage,
            cx,
        ))
    }

    pub(super) fn render_host_popover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let rail_px = self.effective_rail_width(cx);
        render_rail_host_popover(
            &self.state,
            self.host_popover_open,
            rail_px + 4.0,
            FRAME_PAD_PX,
            |this: &mut Self, open| this.host_popover_open = open,
            cx,
        )
    }
}
