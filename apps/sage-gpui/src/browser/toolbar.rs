//! `42px` Browser toolbar (`R08`), Find bar (`R10`), and Device toolbar (`R11`).

use gpui::{
    AnyElement, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Stateful, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, input::Input};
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
    let autofill_on = pane.can_autofill() && (pane.autofill_has_saved || pane.autofill_open);
    let back_on = pane.can_go_back;
    let fwd_on = pane.can_go_forward;
    let security = if matches!(pane.surface, super::EngineSurface::Error(_))
        || matches!(&pane.surface, super::EngineSurface::Live(f) if f.is_error_page)
    {
        UrlSecurityKind::Failed
    } else {
        url_security_kind(pane.current_url.as_deref())
    };
    let sec_icon: AnyElement = match security {
        UrlSecurityKind::SecureHttps => Icon::new(AssetIcon::Lock)
            .size(px(12.5))
            .text_color(p.text_secondary)
            .into_any_element(),
        UrlSecurityKind::InsecureHttp => Icon::new(IconName::TriangleAlert)
            .size(px(13.0))
            .text_color(p.warning)
            .into_any_element(),
        UrlSecurityKind::Failed => Icon::new(IconName::CircleAlert)
            .size(px(13.0))
            .text_color(p.text_muted)
            .into_any_element(),
        UrlSecurityKind::Loopback | UrlSecurityKind::Empty => Icon::new(IconName::Globe)
            .size(px(13.0))
            .text_color(p.text_muted)
            .into_any_element(),
    };
    let reload_or_stop = if loading {
        nav_icon_btn("browser-stop", IconName::Close, "Stop loading", true, p)
            .debug_selector(|| "browser-stop".into())
            .on_click(cx.listener(|this, _, _, cx| this.stop_loading(cx)))
    } else {
        nav_icon_btn(
            "browser-reload",
            IconName::RefreshCw,
            "Reload page",
            true,
            p,
        )
        .debug_selector(|| "browser-reload".into())
        .on_click(cx.listener(|this, _, window, cx| this.reload_page(window, cx)))
    };

    let show_full_url = pane.state.read(cx).browser_prefs.show_full_url;
    // P3-14: while navigating, display the typed/pending target URL's host immediately on Enter
    // rather than keeping the stale committed host until the new document finishes committing.
    let typed_url = loading
        .then(|| pane.url_input.read(cx).value().to_string())
        .filter(|v| !v.trim().is_empty() && super::omnibox::looks_like_url(v));
    let active_display_url = typed_url.as_deref().or(pane.current_url.as_deref());
    let centered_host = (!pane.url_focused && !pane.url_dirty && !show_full_url)
        .then(|| active_display_url.map(|u| super::omnibox::format_display_url(u, false)))
        .flatten();
    let show_sec_badge = pane.url_focused
        || pane.url_dirty
        || pane.omnibox.site_info_open
        || security != UrlSecurityKind::SecureHttps;
    let ask_pill = super::comment_ui::render_ask_harness_pill(pane, p, cx);
    let bar = h_flex()
        .h(px(42.0))
        .w_full()
        .px(px(6.0))
        .gap(px(2.0))
        .items_center()
        .bg(p.card)
        .border_b_1()
        .border_color(p.hairline)
        .child(
            nav_icon_btn("browser-back", IconName::ArrowLeft, "Back", back_on, p).when(
                back_on,
                |d| {
                    d.on_click(cx.listener(|this, _, _, cx| this.go_back(cx)))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.open_nav_history_menu(false, cx);
                            }),
                        )
                },
            ),
        )
        .child(
            nav_icon_btn("browser-fwd", IconName::ArrowRight, "Forward", fwd_on, p).when(
                fwd_on,
                |d| {
                    d.on_click(cx.listener(|this, _, _, cx| this.go_forward(cx)))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.open_nav_history_menu(true, cx);
                            }),
                        )
                },
            ),
        )
        .child(reload_or_stop)
        .child(ask_pill)
        .child(
            h_flex()
                .id("browser-url-bar")
                .debug_selector(|| "browser-url-bar".into())
                .flex_1()
                .min_w(px(64.0))
                .h(px(28.0))
                .px(px(8.0))
                .gap(px(4.0))
                .items_center()
                .rounded_full()
                .bg(p.composer)
                .border_1()
                .border_color(p.hairline_strong)
                .capture_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                    this.on_url_bar_key_down(ev, window, cx);
                }))
                .when(show_sec_badge, |bar| {
                    bar.child(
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
                            .tooltip(|win, cx| Tooltip::new("Site information").build(win, cx))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.url_focused = false;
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
                })
                .child(
                    div()
                        .id("browser-url-input-wrap")
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .items_center()
                        .capture_any_mouse_down(cx.listener(
                            |this, ev: &gpui::MouseDownEvent, window, cx| {
                                if ev.button == MouseButton::Left && !this.url_focused {
                                    window.prevent_default();
                                    cx.stop_propagation();
                                    this.focus_address_bar(window, cx);
                                }
                            },
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .when(centered_host.is_some(), |d| d.opacity(0.0))
                                .child(
                                    Input::new(&pane.url_input)
                                        .small()
                                        .appearance(false)
                                        .bordered(false),
                                ),
                        )
                        .when_some(centered_host, |wrap, host| {
                            wrap.child(
                                h_flex()
                                    .id("browser-url-host-pill")
                                    .debug_selector(|| "browser-url-host-pill".into())
                                    .absolute()
                                    .inset_0()
                                    .bg(p.composer)
                                    .items_center()
                                    .justify_center()
                                    .cursor_text()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(12.5))
                                            .text_color(p.text_primary)
                                            .child(host),
                                    ),
                            )
                        }),
                ),
        )
        .when(autofill_on, |bar| {
            bar.child(
                div()
                    .id("browser-autofill-trigger")
                    .debug_selector(|| "browser-autofill-trigger".into())
                    .size(px(28.0))
                    .flex_shrink_0()
                    .rounded(px(7.0))
                    .border_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .tooltip(|win, cx| Tooltip::new("Autofill saved password").build(win, cx))
                    .when(pane.autofill_open, |d| {
                        d.bg(p.accent_surface).border_color(p.accent)
                    })
                    .when(!pane.autofill_open, |d| {
                        d.border_color(gpui::transparent_black())
                            .hover(|h| h.bg(p.row_hover))
                    })
                    .on_click(cx.listener(|this, _, win, cx| {
                        this.toggle_autofill_popover(win, cx);
                    }))
                    .child(Icon::new(AssetIcon::Lock).size(px(13.0)).text_color(
                        if pane.autofill_open {
                            p.accent
                        } else {
                            p.text_secondary
                        },
                    )),
            )
        })
        .children(super::downloads_ui::render_downloads_toolbar_button(
            pane, p, cx,
        ))
        .child(
            nav_icon_btn(
                "browser-menu-trigger",
                IconName::Ellipsis,
                "More options",
                true,
                p,
            )
            .when(pane.menu_open, |d| d.bg(p.row_selected))
            .on_click(cx.listener(|this, _, win, cx| {
                this.menu_open = crate::popover::PopoverDismissRegistry::should_open_on_toggle(
                    "browser-menu",
                    this.menu_open,
                    win,
                    cx,
                );
                this.autofill_open = false;
                cx.notify();
            })),
        );
    bar.into_any_element()
}

pub(super) fn render_device_bar(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let vp = pane.effective_viewport();
    let (w, h) = (vp.css_width, vp.css_height);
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

pub(super) fn nav_icon_btn(
    id: &'static str,
    icon: IconName,
    tip: &'static str,
    enabled: bool,
    p: SagePalette,
) -> Stateful<Div> {
    let fg: Hsla = if enabled {
        p.text_secondary
    } else {
        p.text_disabled
    };
    div()
        .id(id)
        .debug_selector(move || id.into())
        .size(px(28.0))
        .flex_shrink_0()
        .rounded(px(7.0))
        .flex()
        .items_center()
        .justify_center()
        .tooltip(move |win, cx| Tooltip::new(tip).build(win, cx))
        .when(enabled, |d| d.cursor_pointer().hover(|h| h.bg(p.row_hover)))
        .child(Icon::new(icon).size(px(14.0)).text_color(fg))
}
