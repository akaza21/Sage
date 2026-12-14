//! `⋮` Browser menu `#262624` popover (`R09`): zoom, Find, Device toolbar, URL & engine controls.

use gpui::{
    AnyElement, Context, Div, ElementId, InteractiveElement, IntoElement, ParentElement,
    SharedString, Stateful, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::{Icon, IconName, h_flex};

use crate::popover::{popover_surface, render_anchored_popover};
use crate::theme::SagePalette;

use super::BrowserPane;

pub(super) fn render_browser_menu(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let live = pane.is_live();
    let zoom_label = format!("{}%", pane.zoom_pct);
    let can_out = pane.zoom_pct > 50;
    let can_in = pane.zoom_pct < 200;

    let card = popover_surface(&p)
        .w(px(228.0))
        .p(px(4.0))
        .child(
            h_flex()
                .h(px(32.0))
                .px(px(8.0))
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(p.text_body)
                        .child("Zoom"),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            zoom_btn("browser-zoom-out", IconName::Minus, can_out, p).when(
                                can_out,
                                |d| {
                                    d.on_click(cx.listener(|this, _, _, cx| {
                                        this.adjust_zoom(-25, cx);
                                    }))
                                },
                            ),
                        )
                        .child(
                            div()
                                .id("browser-zoom-reset")
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .text_size(px(11.5))
                                .text_color(p.text_secondary)
                                .cursor_pointer()
                                .hover(|h| h.bg(p.row_hover))
                                .on_click(cx.listener(|this, _, _, cx| this.reset_zoom(cx)))
                                .child(zoom_label),
                        )
                        .child(zoom_btn("browser-zoom-in", IconName::Plus, can_in, p).when(
                            can_in,
                            |d| {
                                d.on_click(cx.listener(|this, _, _, cx| {
                                    this.adjust_zoom(25, cx);
                                }))
                            },
                        )),
                ),
        )
        .child(separator(p))
        .child(
            menu_row(
                "browser-menu-find",
                IconName::Search,
                "Find in page",
                pane.find_open,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.find_open = !this.find_open;
                this.menu_open = false;
                if !this.find_open {
                    this.find_matches = None;
                    this.find_task = None;
                }
                cx.notify();
            })),
        )
        .child(
            menu_row(
                "browser-menu-device",
                IconName::Frame,
                "Device toolbar",
                pane.device_toolbar_open,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.device_toolbar_open = !this.device_toolbar_open;
                this.menu_open = false;
                cx.notify();
            })),
        )
        .child(
            menu_row(
                "browser-menu-pin",
                IconName::Plus,
                "Pin web app",
                pane.pin_form_open,
                p,
            )
            .on_click(cx.listener(|this, _, window, cx| this.toggle_pin_form(window, cx))),
        )
        .child(separator(p))
        .child(
            menu_row("browser-menu-copy", IconName::Copy, "Copy URL", false, p)
                .on_click(cx.listener(|this, _, _, cx| this.copy_current_url(cx))),
        )
        .child(
            menu_row(
                "browser-menu-ext",
                IconName::ExternalLink,
                "Open externally",
                false,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let raw = this.url_input.read(cx).value().to_string();
                let target = if raw.trim().is_empty() {
                    this.current_url.clone().unwrap_or_default()
                } else {
                    raw
                };
                this.open_external(target, cx);
            })),
        )
        .child(separator(p))
        .child(if live {
            danger_row(
                "browser-menu-stop",
                IconName::CircleX,
                "Stop live engine",
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| this.stop_live_engine(cx)))
        } else {
            menu_row(
                "browser-menu-launch",
                IconName::Play,
                "Launch live engine",
                false,
                p,
            )
            .on_click(cx.listener(|this, _, window, cx| this.launch_live_engine(window, cx)))
        })
        .into_any_element();
    let dismiss_ent = cx.entity();
    let anchor = div().absolute().top(px(44.0)).right(px(8.0));
    render_anchored_popover(
        "browser-menu",
        anchor,
        card,
        move |cx| {
            dismiss_ent.update(cx, |this, cx| {
                if std::mem::take(&mut this.menu_open) {
                    cx.notify();
                    true
                } else {
                    false
                }
            })
        },
        cx,
    )
}

fn zoom_btn(id: &'static str, icon: IconName, enabled: bool, p: SagePalette) -> Stateful<Div> {
    let fg = if enabled {
        p.text_body
    } else {
        p.text_disabled
    };
    div()
        .id(id)
        .size(px(24.0))
        .rounded(px(6.0))
        .bg(p.composer)
        .border_1()
        .border_color(p.hairline)
        .flex()
        .items_center()
        .justify_center()
        .when(enabled, |d| d.cursor_pointer().hover(|h| h.bg(p.row_hover)))
        .child(Icon::new(icon).size(px(12.0)).text_color(fg))
}

fn menu_row(
    id: impl Into<ElementId>,
    icon: IconName,
    label: &'static str,
    checked: bool,
    p: SagePalette,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .h(px(30.0))
        .px(px(8.0))
        .gap(px(8.0))
        .items_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(move |h| h.bg(p.row_hover))
        .child(Icon::new(icon).size(px(13.0)).text_color(p.text_secondary))
        .child(
            div()
                .flex_1()
                .text_size(px(12.5))
                .text_color(p.text_body)
                .child(label),
        )
        .when(checked, |d| {
            d.child(
                Icon::new(IconName::Check)
                    .size(px(13.0))
                    .text_color(p.accent),
            )
        })
}

fn danger_row(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    p: SagePalette,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .h(px(30.0))
        .px(px(8.0))
        .gap(px(8.0))
        .items_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(move |h| h.bg(p.row_hover))
        .child(Icon::new(icon).size(px(13.0)).text_color(p.danger))
        .child(
            div()
                .flex_1()
                .text_size(px(12.5))
                .text_color(p.danger)
                .child(SharedString::from(label)),
        )
}

fn separator(p: SagePalette) -> Div {
    div().h(px(1.0)).mx(px(6.0)).my(px(4.0)).bg(p.hairline)
}
