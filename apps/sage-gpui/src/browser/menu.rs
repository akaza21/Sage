//! `⋯` Browser menu popover (`R09`, `LL7`, ref `17-browser-menu.png`): Find, Print, Zoom,
//! Device toolbar, Take a screenshot, Passwords, Downloads, History, Clear data, & Sage actions.

use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, Stateful,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::popover::{popover_menu_row_shell, popover_surface, render_anchored_popover};
use crate::state::{BrowserSettingsTarget, SettingsSection};
use crate::theme::SagePalette;

use super::BrowserPane;

fn menu_row(
    id: &'static str,
    icon: impl Into<Icon>,
    label: &'static str,
    checked: bool,
    p: &SagePalette,
) -> Stateful<Div> {
    popover_menu_row_shell(id, p)
        .debug_selector(move || id.into())
        .child(icon.into().size(px(13.0)).text_color(p.text_secondary))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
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

fn settings_row(
    id: &'static str,
    icon: impl Into<Icon>,
    label: &'static str,
    target: Option<BrowserSettingsTarget>,
    p: &SagePalette,
    cx: &mut Context<BrowserPane>,
) -> Stateful<Div> {
    menu_row(id, icon, label, false, p).on_click(cx.listener(move |this, _, _, cx| {
        this.menu_open = false;
        this.state.update(cx, |s, cx| match target {
            Some(t) => s.open_browser_settings(t, cx),
            None => s.open_settings_section(SettingsSection::Passwords, cx),
        });
        cx.notify();
    }))
}

fn active_page_url(pane: &BrowserPane, cx: &Context<BrowserPane>) -> String {
    pane.current_url
        .clone()
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(|| pane.url_input.read(cx).value().trim().to_owned())
}

pub(super) fn render_browser_menu(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let zoom_label = format!("{}%", pane.zoom_pct);
    let (can_out, can_in) = (pane.zoom_pct > 50, pane.zoom_pct < 200);
    let zoom_row = h_flex()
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
                    zoom_btn("browser-zoom-out", IconName::Minus, can_out, p).when(can_out, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| this.adjust_zoom(-25, cx)))
                    }),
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
                .child(
                    zoom_btn("browser-zoom-in", IconName::Plus, can_in, p).when(can_in, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| this.adjust_zoom(25, cx)))
                    }),
                ),
        );
    let card = popover_surface(&p)
        .w(px(236.0))
        .p(px(4.0))
        .child(
            menu_row(
                "browser-menu-find",
                IconName::Search,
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
            menu_row("browser-menu-print", IconName::FileText, "Print", false, &p).on_click(
                cx.listener(|this, _, _, cx| {
                    this.menu_open = false;
                    let target = active_page_url(this, cx);
                    if target.is_empty() {
                        this.toast("No page open to print.", true, cx);
                    } else {
                        this.open_external(target, cx);
                        this.toast("Opened in default browser to print.", false, cx);
                    }
                }),
            ),
        )
        .child(separator(p))
        .child(zoom_row)
        .child(separator(p))
        .child(
            menu_row(
                "browser-menu-device",
                IconName::Frame,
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
            menu_row(
                "browser-menu-screenshot",
                AssetIcon::Images,
                "Take a screenshot",
                pane.annotation.area_capture_armed,
                &p,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.menu_open = false;
                if !this.comment_mode {
                    this.toggle_comment_mode(window, cx);
                }
                this.annotation.area_capture_armed = true;
                cx.notify();
            })),
        )
        .child(separator(p))
        .child(settings_row(
            "browser-menu-passwords",
            AssetIcon::Lock,
            "Passwords and autofill",
            None,
            &p,
            cx,
        ))
        .child(
            menu_row(
                "browser-menu-downloads",
                AssetIcon::Download,
                "Downloads",
                pane.downloads_open,
                &p,
            )
            .on_click(cx.listener(|this, _, _, cx| this.open_downloads_popover(cx))),
        )
        .child(settings_row(
            "browser-menu-history",
            IconName::BookOpen,
            "History",
            Some(BrowserSettingsTarget::History),
            &p,
            cx,
        ))
        .child(settings_row(
            "browser-menu-clear-data",
            IconName::Delete,
            "Clear browsing data…",
            Some(BrowserSettingsTarget::ClearData),
            &p,
            cx,
        ))
        .child(separator(p))
        .child(
            menu_row("browser-menu-new-tab", IconName::Plus, "New tab", false, &p).on_click(
                cx.listener(|this, _, _, cx| {
                    this.menu_open = false;
                    this.state
                        .update(cx, |s, cx| s.open_new_browser_tab(None, cx));
                    cx.notify();
                }),
            ),
        )
        .child(
            menu_row(
                "browser-menu-console",
                IconName::SquareTerminal,
                "Console",
                pane.console.open,
                &p,
            )
            .on_click(cx.listener(|this, _, _, cx| this.toggle_console_drawer(cx))),
        )
        .child(
            menu_row(
                "browser-menu-pin",
                AssetIcon::Pin,
                "Pin web app",
                pane.pin_form_open,
                &p,
            )
            .on_click(cx.listener(|this, _, window, cx| this.toggle_pin_form(window, cx))),
        )
        .child(
            menu_row("browser-menu-copy", IconName::Copy, "Copy URL", false, &p)
                .on_click(cx.listener(|this, _, _, cx| this.copy_current_url(cx))),
        )
        .child(
            menu_row(
                "browser-menu-ext",
                IconName::ExternalLink,
                "Open externally",
                false,
                &p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let target = active_page_url(this, cx);
                this.open_external(target, cx);
            })),
        )
        .child(settings_row(
            "browser-menu-settings",
            IconName::Settings2,
            "Browser settings",
            Some(BrowserSettingsTarget::General),
            &p,
            cx,
        ))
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
