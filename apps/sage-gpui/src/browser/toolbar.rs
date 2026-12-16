//! `42px` Browser toolbar (`R08`), Find bar (`R10`), and Device toolbar (`R11`).

use gpui::{
    AnyElement, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Stateful, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, input::Input, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::theme::SagePalette;

use super::omnibox::{UrlSecurityKind, url_security_kind};
use super::{BrowserPane, DeviceViewport};

pub(super) fn render_toolbar(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let loading = pane.nav.loading;
    let autofill_on = pane.can_autofill();
    let back_on = pane.can_go_back;
    let fwd_on = pane.can_go_forward;
    let annotate = pane.annotate_active;
    let security = url_security_kind(pane.current_url.as_deref());
    let sec_icon: AnyElement = match security {
        UrlSecurityKind::SecureHttps => Icon::new(AssetIcon::Lock)
            .size(px(12.5))
            .text_color(p.text_secondary)
            .into_any_element(),
        UrlSecurityKind::InsecureHttp => Icon::new(IconName::TriangleAlert)
            .size(px(13.0))
            .text_color(p.warning)
            .into_any_element(),
        UrlSecurityKind::Loopback | UrlSecurityKind::Empty => Icon::new(IconName::Globe)
            .size(px(13.0))
            .text_color(p.text_muted)
            .into_any_element(),
    };
    let reload_or_stop = if loading {
        nav_icon_btn("browser-stop", IconName::Close, true, p)
            .debug_selector(|| "browser-stop".into())
            .on_click(cx.listener(|this, _, _, cx| this.stop_loading(cx)))
    } else {
        nav_icon_btn("browser-reload", IconName::RefreshCw, true, p)
            .debug_selector(|| "browser-reload".into())
            .on_click(cx.listener(|this, _, window, cx| this.reload_page(window, cx)))
    };

    let bar = h_flex()
        .h(px(42.0))
        .w_full()
        .px(px(8.0))
        .gap(px(4.0))
        .items_center()
        .bg(p.card)
        .border_b_1()
        .border_color(p.hairline)
        .child(
            nav_icon_btn("browser-back", IconName::ArrowLeft, back_on, p).when(back_on, |d| {
                d.on_click(cx.listener(|this, _, _, cx| this.go_back(cx)))
            }),
        )
        .child(
            nav_icon_btn("browser-fwd", IconName::ArrowRight, fwd_on, p).when(fwd_on, |d| {
                d.on_click(cx.listener(|this, _, _, cx| this.go_forward(cx)))
            }),
        )
        .child(reload_or_stop)
        .child(
            div()
                .id("browser-annotate-toggle")
                .size(px(28.0))
                .flex_shrink_0()
                .rounded(px(7.0))
                .border_1()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(annotate, |d| d.bg(p.accent_surface).border_color(p.accent))
                .when(!annotate, |d| {
                    d.border_color(gpui::transparent_black())
                        .hover(|h| h.bg(p.row_hover))
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.annotate_active = !this.annotate_active;
                    this.menu_open = false;
                    this.autofill_open = false;
                    cx.notify();
                }))
                .child(
                    Icon::new(IconName::Inspector)
                        .size(px(14.0))
                        .text_color(if annotate { p.accent } else { p.text_secondary }),
                ),
        )
        .child(
            h_flex()
                .id("browser-url-bar")
                .debug_selector(|| "browser-url-bar".into())
                .flex_1()
                .min_w_0()
                .h(px(28.0))
                .px(px(10.0))
                .gap(px(6.0))
                .items_center()
                .rounded_full()
                .bg(p.composer)
                .border_1()
                .border_color(p.hairline_strong)
                .capture_any_mouse_down(cx.listener(
                    |this, ev: &gpui::MouseDownEvent, window, cx| {
                        if ev.button == MouseButton::Left {
                            this.on_url_bar_mouse_down(ev.position, window, cx);
                        }
                    },
                ))
                .capture_any_mouse_up(cx.listener(|this, ev: &gpui::MouseUpEvent, window, cx| {
                    if ev.button == MouseButton::Left {
                        this.on_url_bar_mouse_up(ev.position, window, cx);
                    }
                }))
                .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                    this.on_url_bar_key_down(ev, cx);
                }))
                .child(
                    div()
                        .id("browser-url-security")
                        .debug_selector(|| "browser-url-security".into())
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .px(px(3.0))
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .hover(|h| h.bg(p.row_hover))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, window, cx| {
                            window.focus(&this.pane_focus, cx);
                            this.omnibox.site_info_open = !this.omnibox.site_info_open;
                            this.menu_open = false;
                            this.autofill_open = false;
                            this.omnibox.open = false;
                            cx.notify();
                        }))
                        .child(sec_icon)
                        .when(security == UrlSecurityKind::InsecureHttp, |d| {
                            d.child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(p.warning)
                                    .child("Not secure"),
                            )
                        }),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new(&pane.url_input)
                            .small()
                            .appearance(false)
                            .bordered(false),
                    ),
                ),
        )
        .child(
            div()
                .id("browser-autofill-trigger")
                .size(px(28.0))
                .flex_shrink_0()
                .rounded(px(7.0))
                .border_1()
                .flex()
                .items_center()
                .justify_center()
                .when(pane.autofill_open && autofill_on, |d| {
                    d.bg(p.accent_surface).border_color(p.accent)
                })
                .when(!(pane.autofill_open && autofill_on), |d| {
                    d.border_color(gpui::transparent_black())
                })
                .when(autofill_on, |d| {
                    d.cursor_pointer()
                        .hover(|h| h.bg(p.row_hover))
                        .on_click(cx.listener(|this, _, win, cx| {
                            this.toggle_autofill_popover(win, cx);
                        }))
                })
                .child(
                    Icon::new(IconName::EyeOff)
                        .size(px(14.0))
                        .text_color(if !autofill_on {
                            p.text_disabled
                        } else if pane.autofill_open {
                            p.accent
                        } else {
                            p.text_secondary
                        }),
                ),
        )
        .child(
            div()
                .id("browser-menu-trigger")
                .size(px(28.0))
                .flex_shrink_0()
                .rounded(px(7.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(pane.menu_open, |d| d.bg(p.row_selected))
                .hover(|h| h.bg(p.row_hover))
                .on_click(cx.listener(|this, _, win, cx| {
                    this.menu_open = crate::popover::PopoverDismissRegistry::should_open_on_toggle(
                        "browser-menu",
                        this.menu_open,
                        win,
                        cx,
                    );
                    this.autofill_open = false;
                    cx.notify();
                }))
                .child(
                    Icon::new(IconName::EllipsisVertical)
                        .size(px(14.0))
                        .text_color(p.text_secondary),
                ),
        );
    v_flex()
        .w_full()
        .flex_shrink_0()
        .child(bar)
        .when(loading, |col| {
            col.child(
                div()
                    .id("browser-loading-bar")
                    .debug_selector(|| "browser-loading-bar".into())
                    .w_full()
                    .h(px(2.0))
                    .bg(p.accent),
            )
        })
        .into_any_element()
}

pub(super) fn render_find_bar(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let badge = match pane.find_matches {
        Some(1) => "1 match".to_owned(),
        Some(n) => format!("{n} matches"),
        None => String::new(),
    };
    h_flex()
        .h(px(34.0))
        .px(px(10.0))
        .gap(px(8.0))
        .items_center()
        .bg(p.subcard)
        .debug_selector(|| "browser-find-bar".into())
        .border_b_1()
        .border_color(p.hairline)
        .child(
            Icon::new(IconName::Search)
                .size(px(13.0))
                .text_color(p.text_muted),
        )
        .child(
            div().flex_1().min_w_0().child(
                Input::new(&pane.find_input)
                    .small()
                    .appearance(false)
                    .bordered(false),
            ),
        )
        .when(!badge.is_empty(), |el| {
            el.child(
                div()
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(5.0))
                    .bg(p.row_selected)
                    .text_size(px(11.0))
                    .text_color(p.text_secondary)
                    .child(badge),
            )
        })
        .child(
            nav_icon_btn("browser-find-close", IconName::Close, true, p).on_click(cx.listener(
                |this, _, _, cx| {
                    this.find_open = false;
                    this.find_matches = None;
                    this.find_task = None;
                    cx.notify();
                },
            )),
        )
        .into_any_element()
}

pub(super) fn render_device_bar(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let (w, h, _, _) = pane.effective_viewport();
    h_flex()
        .h(px(34.0))
        .px(px(10.0))
        .gap(px(6.0))
        .items_center()
        .justify_between()
        .bg(p.subcard)
        .border_b_1()
        .border_color(p.hairline)
        .child(
            h_flex()
                .items_center()
                .gap(px(4.0))
                .children(DeviceViewport::ALL.into_iter().map(|mode| {
                    let on = pane.viewport == mode;
                    let text = match mode {
                        DeviceViewport::Desktop => "Desktop",
                        DeviceViewport::Tablet => "Tablet 768×1024",
                        DeviceViewport::Mobile => "Mobile 390×844",
                    };
                    div()
                        .id(mode.id())
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(6.0))
                        .text_size(px(11.5))
                        .cursor_pointer()
                        .when(on, |d| {
                            d.bg(p.accent_surface)
                                .text_color(p.accent_text)
                                .font_weight(FontWeight::MEDIUM)
                        })
                        .when(!on, |d| {
                            d.text_color(p.text_secondary).hover(|h| h.bg(p.row_hover))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_viewport_mode(mode, cx);
                        }))
                        .child(text)
                })),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(p.text_muted)
                        .child(format!("{w} × {h}")),
                )
                .child(
                    h_flex()
                        .id("browser-device-rotate")
                        .px(px(7.0))
                        .py(px(3.0))
                        .gap(px(4.0))
                        .items_center()
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .bg(p.composer)
                        .border_1()
                        .border_color(p.hairline)
                        .hover(|h| h.bg(p.row_hover))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_rotate(cx)))
                        .child(
                            Icon::new(IconName::RotateCw)
                                .size(px(12.0))
                                .text_color(p.text_body),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(p.text_body)
                                .child("Rotate"),
                        ),
                ),
        )
        .into_any_element()
}

fn nav_icon_btn(id: &'static str, icon: IconName, enabled: bool, p: SagePalette) -> Stateful<Div> {
    let fg: Hsla = if enabled {
        p.text_secondary
    } else {
        p.text_disabled
    };
    div()
        .id(id)
        .size(px(28.0))
        .flex_shrink_0()
        .rounded(px(7.0))
        .flex()
        .items_center()
        .justify_center()
        .when(enabled, |d| d.cursor_pointer().hover(|h| h.bg(p.row_hover)))
        .child(Icon::new(icon).size(px(14.0)).text_color(fg))
}
