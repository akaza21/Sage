//! `⋮` Browser menu `#262624` popover (`R09`): zoom, Find, Device toolbar, URL & engine controls.

use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, Stateful,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};

use crate::popover::{popover_menu_row, popover_surface, render_anchored_popover};
use crate::state::BrowserSettingsTarget;
use crate::theme::SagePalette;

use super::BrowserPane;

pub(super) fn render_browser_menu(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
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
            popover_menu_row(
                "browser-menu-new-tab",
                Some(IconName::Plus),
                "New tab",
                false,
                &p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.menu_open = false;
                this.state
                    .update(cx, |s, cx| s.open_new_browser_tab(None, cx));
                cx.notify();
            })),
        )
        .child(
            popover_menu_row(
                "browser-menu-find",
                Some(IconName::Search),
                "Find in page",
                pane.find_open,
                &p,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.menu_open = false;
                if this.find_open {
                    this.close_find_bar(window, cx);
                } else {
                    this.open_find_bar(window, cx);
                }
            })),
        )
        .child(
            popover_menu_row(
                "browser-menu-device",
                Some(IconName::Frame),
                "Device toolbar",
                pane.device_toolbar_open,
                &p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.device_toolbar_open = !this.device_toolbar_open;
                this.menu_open = false;
                cx.notify();
            })),
        )
        .child(
            popover_menu_row(
                "browser-menu-console",
                Some(IconName::SquareTerminal),
                "Console",
                pane.console.open,
                &p,
            )
            .on_click(cx.listener(|this, _, _, cx| this.toggle_console_drawer(cx))),
        )
        .child(
            popover_menu_row(
                "browser-menu-pin",
                Some(IconName::Plus),
                "Pin web app",
                pane.pin_form_open,
                &p,
            )
            .on_click(cx.listener(|this, _, window, cx| this.toggle_pin_form(window, cx))),
        )
        .child(separator(p))
        .child(
            popover_menu_row(
                "browser-menu-history",
                Some(IconName::BookOpen),
                "History",
                false,
                &p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.menu_open = false;
                this.state.update(cx, |s, cx| {
                    s.open_browser_settings(BrowserSettingsTarget::History, cx)
                });
                cx.notify();
            })),
        )
        .child(
            popover_menu_row(
                "browser-menu-downloads",
                Some(IconName::FolderOpen),
                "Downloads",
                pane.downloads_open,
                &p,
            )
            .debug_selector(|| "browser-menu-downloads".into())
            .on_click(cx.listener(|this, _, _, cx| {
                this.open_downloads_popover(cx);
            })),
        )
        .child(
            popover_menu_row(
                "browser-menu-clear-data",
                Some(IconName::Delete),
                "Clear browsing data…",
                false,
                &p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.menu_open = false;
                this.state.update(cx, |s, cx| {
                    s.open_browser_settings(BrowserSettingsTarget::ClearData, cx)
                });
                cx.notify();
            })),
        )
        .child(
            popover_menu_row(
                "browser-menu-settings",
                Some(IconName::Settings2),
                "Browser settings",
                false,
                &p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.menu_open = false;
                this.state.update(cx, |s, cx| {
                    s.open_browser_settings(BrowserSettingsTarget::General, cx)
                });
                cx.notify();
            })),
        )
        .child(separator(p))
        .child(
            popover_menu_row(
                "browser-menu-copy",
                Some(IconName::Copy),
                "Copy URL",
                false,
                &p,
            )
            .on_click(cx.listener(|this, _, _, cx| this.copy_current_url(cx))),
        )
        .child(
            popover_menu_row(
                "browser-menu-ext",
                Some(IconName::ExternalLink),
                "Open externally",
                false,
                &p,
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

fn separator(p: SagePalette) -> Div {
    div().h(px(1.0)).mx(px(6.0)).my(px(4.0)).bg(p.hairline)
}

/// Anchored popover for `⋯ -> Pin web app` (`T6`, replacing the always-on Pinned Apps bar).
pub(super) fn render_pin_app_popover(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let card = popover_surface(&p)
        .debug_selector(|| "browser-pin-app-popover".into())
        .w(px(280.0))
        .p(px(10.0))
        .gap(px(8.0))
        .child(
            div()
                .text_size(px(12.5))
                .font_semibold()
                .text_color(p.text_primary)
                .child("Pin web app"),
        )
        .child(
            v_flex()
                .gap(px(6.0))
                .child(Input::new(&pane.pin_title_input).small())
                .child(Input::new(&pane.pin_url_input).small()),
        )
        .child(
            h_flex()
                .justify_end()
                .gap(px(6.0))
                .child(
                    Button::new("browser-cancel-pin")
                        .label("Cancel")
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pin_form_open = false;
                            crate::popover::PopoverDismissRegistry::unregister(
                                "browser-pin-form",
                                cx,
                            );
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("browser-save-pin")
                        .label("Save")
                        .icon(IconName::Check)
                        .small()
                        .primary()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.submit_pin_app(window, cx);
                        })),
                ),
        )
        .into_any_element();
    let dismiss_ent = cx.entity();
    render_anchored_popover(
        "browser-pin-form",
        div().absolute().top(px(44.0)).right(px(8.0)),
        card,
        move |cx| {
            dismiss_ent.update(cx, |this, cx| {
                let was = std::mem::take(&mut this.pin_form_open);
                if was {
                    cx.notify();
                }
                was
            })
        },
        cx,
    )
}
