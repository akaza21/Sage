//! `⋯` Browser menu popover (`MM5`, `P2-6`, `P3-18`, ref `17-browser-menu.png`): Find, Zoom
//! (segmented pill + reset), Device toolbar, Take a screenshot, Passwords, Downloads, History,
//! Clear data, and Sage actions. `Print` is omitted (scope cut: headless Chromium has no native
//! print dialog).

use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, Stateful,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};

use crate::popover::{popover_menu_row_shell, popover_surface, render_anchored_popover};
use crate::state::{BrowserSettingsTarget, SettingsSection};
use crate::theme::SagePalette;

use super::BrowserPane;

impl BrowserPane {
    pub(crate) fn has_open_popover(&self) -> bool {
        self.menu_open
            || self.pin_form_open
            || self.downloads_open
            || self.autofill_open
            || self.omnibox.site_info_open
            || self.nav_history_menu.is_some()
            || self.page_context_menu.is_some()
    }
}

fn menu_row(
    id: &'static str,
    label: &'static str,
    chevron: bool,
    p: &SagePalette,
) -> Stateful<Div> {
    popover_menu_row_shell(id, p)
        .debug_selector(move || id.into())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.5))
                .text_color(p.text_body)
                .child(label),
        )
        .when(chevron, |d| {
            d.child(
                Icon::new(IconName::ChevronRight)
                    .size(px(13.0))
                    .text_color(p.text_muted),
            )
        })
}

fn settings_row(
    id: &'static str,
    label: &'static str,
    chevron: bool,
    target: Option<BrowserSettingsTarget>,
    p: &SagePalette,
    cx: &mut Context<BrowserPane>,
) -> Stateful<Div> {
    menu_row(id, label, chevron, p).on_click(cx.listener(move |this, _, _, cx| {
        this.menu_open = false;
        this.state.update(cx, |s, cx| match target {
            Some(t) => s.open_browser_settings(t, cx),
            None => s.open_settings_section(SettingsSection::Passwords, cx),
        });
        cx.notify();
    }))
}

pub(super) fn render_browser_menu(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let zoom_label = format!("{}%", pane.zoom_pct);
    let (can_out, can_in, can_reset) = (
        pane.zoom_pct > 50,
        pane.zoom_pct < 200,
        pane.zoom_pct != 100,
    );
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
                    h_flex()
                        .h(px(24.0))
                        .items_center()
                        .rounded(px(6.0))
                        .bg(p.composer)
                        .border_1()
                        .border_color(p.hairline)
                        .overflow_hidden()
                        .child(
                            zoom_seg_btn("browser-zoom-out", IconName::Minus, can_out, p).when(
                                can_out,
                                |d| {
                                    d.on_click(
                                        cx.listener(|this, _, _, cx| this.adjust_zoom(-25, cx)),
                                    )
                                },
                            ),
                        )
                        .child(div().w(px(1.0)).h(px(14.0)).bg(p.hairline))
                        .child(
                            div()
                                .px(px(7.0))
                                .text_size(px(11.5))
                                .text_color(p.text_secondary)
                                .child(zoom_label),
                        )
                        .child(div().w(px(1.0)).h(px(14.0)).bg(p.hairline))
                        .child(
                            zoom_seg_btn("browser-zoom-in", IconName::Plus, can_in, p).when(
                                can_in,
                                |d| {
                                    d.on_click(
                                        cx.listener(|this, _, _, cx| this.adjust_zoom(25, cx)),
                                    )
                                },
                            ),
                        ),
                )
                .child(
                    zoom_seg_btn("browser-zoom-reset", IconName::RefreshCw, can_reset, p)
                        .rounded(px(6.0))
                        .bg(p.composer)
                        .border_1()
                        .border_color(p.hairline)
                        .when(can_reset, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| this.reset_zoom(cx)))
                        }),
                ),
        );
    let card = popover_surface(&p)
        .w(px(236.0))
        .p(px(4.0))
        .child(
            menu_row("browser-menu-find", "Find in page", false, &p).on_click(cx.listener(
                |this, _, window, cx| {
                    this.menu_open = false;
                    if this.find_open {
                        this.close_find_bar(window, cx);
                    } else {
                        this.open_find_bar(window, cx);
                    }
                },
            )),
        )
        .child(separator(p))
        .child(zoom_row)
        .child(separator(p))
        .child(
            menu_row("browser-menu-device", "Device toolbar", true, &p).on_click(cx.listener(
                |this, _, _, cx| {
                    this.device_toolbar_open = !this.device_toolbar_open;
                    this.menu_open = false;
                    cx.notify();
                },
            )),
        )
        .child(
            menu_row("browser-menu-screenshot", "Take a screenshot", false, &p).on_click(
                cx.listener(|this, _, window, cx| {
                    this.menu_open = false;
                    if !this.comment_mode {
                        this.toggle_comment_mode(window, cx);
                    }
                    this.annotation.area_capture_armed = true;
                    cx.notify();
                }),
            ),
        )
        .child(separator(p))
        .child(settings_row(
            "browser-menu-passwords",
            "Passwords and autofill",
            true,
            None,
            &p,
            cx,
        ))
        .child(
            menu_row("browser-menu-downloads", "Downloads", false, &p)
                .on_click(cx.listener(|this, _, _, cx| this.open_downloads_popover(cx))),
        )
        .child(settings_row(
            "browser-menu-history",
            "History",
            false,
            Some(BrowserSettingsTarget::History),
            &p,
            cx,
        ))
        .child(settings_row(
            "browser-menu-clear-data",
            "Clear browsing data…",
            false,
            Some(BrowserSettingsTarget::ClearData),
            &p,
            cx,
        ))
        .child(separator(p))
        .child(
            menu_row("browser-menu-new-tab", "New tab", false, &p).on_click(cx.listener(
                |this, _, _, cx| {
                    this.menu_open = false;
                    this.state
                        .update(cx, |s, cx| s.open_new_browser_tab(None, cx));
                    cx.notify();
                },
            )),
        )
        .child(
            menu_row("browser-menu-console", "Console", false, &p)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_console_drawer(cx))),
        )
        .child(
            menu_row("browser-menu-pin", "Pin web app", false, &p)
                .on_click(cx.listener(|this, _, window, cx| this.toggle_pin_form(window, cx))),
        )
        .child(
            menu_row("browser-menu-copy", "Copy URL", false, &p)
                .on_click(cx.listener(|this, _, _, cx| this.copy_current_url(cx))),
        )
        .child(
            menu_row("browser-menu-ext", "Open externally", false, &p).on_click(cx.listener(
                |this, _, _, cx| {
                    let target = this
                        .current_url
                        .clone()
                        .filter(|u| !u.trim().is_empty())
                        .unwrap_or_else(|| this.url_input.read(cx).value().trim().to_owned());
                    this.open_external(target, cx);
                },
            )),
        )
        .child(settings_row(
            "browser-menu-settings",
            "Browser settings",
            false,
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

fn zoom_seg_btn(id: &'static str, icon: IconName, enabled: bool, p: SagePalette) -> Stateful<Div> {
    let fg = if enabled {
        p.text_body
    } else {
        p.text_disabled
    };
    div()
        .id(id)
        .debug_selector(move || id.into())
        .size(px(24.0))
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
