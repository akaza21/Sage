//! `⋯` Browser menu popover (`MM5`, `P2-6`, `P3-18`, ref `17-browser-menu.png`): Find, Zoom
//! (segmented pill + reset), Device toolbar, Take a screenshot, Passwords, Downloads, History,
//! Clear data, and Sage actions. `Print` is omitted (scope cut: headless Chromium has no native
//! print dialog).

use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, Stateful,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};

use crate::popover::popover_surface;
use crate::state::{BrowserSettingsTarget, SettingsSection};
use crate::theme::SagePalette;
use crate::ui::{CanDisable, KeyboardStop as _, MenuRow, menu_separator, picks, with_menu_keys};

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

fn settings_row(
    id: &'static str,
    label: &'static str,
    target: Option<BrowserSettingsTarget>,
    p: &SagePalette,
    cx: &Context<BrowserPane>,
) -> CanDisable {
    let row = MenuRow::new(id, label).submenu(target.is_none());
    let open = picks(&cx.entity(), move |pane: &mut BrowserPane, _, cx| {
        pane.menu_open = false;
        pane.state.update(cx, |s, cx| match target {
            Some(target) => s.open_browser_settings(target, cx),
            None => s.open_settings_section(SettingsSection::Passwords, cx),
        });
        cx.notify();
    });
    row.build_focusable(0, p).on_click(open)
}

pub(super) fn render_browser_menu(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let zoom = |id, icon, label, enabled, run: fn(&mut BrowserPane, &mut Context<BrowserPane>)| {
        zoom_seg_btn(id, icon, label, enabled, p).when(enabled, |button| {
            button.on_click(cx.listener(move |pane, _, _, cx| run(pane, cx)))
        })
    };
    let line = || div().w(px(1.0)).h(px(14.0)).bg(p.hairline);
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
                        .child(zoom(
                            "browser-zoom-out",
                            IconName::Minus,
                            "Zoom out",
                            pane.zoom_pct > 50,
                            |pane, cx| pane.adjust_zoom(-25, cx),
                        ))
                        .child(line())
                        .child(
                            div()
                                .px(px(7.0))
                                .text_size(px(11.5))
                                .text_color(p.text_secondary)
                                .child(format!("{}%", pane.zoom_pct)),
                        )
                        .child(line())
                        .child(zoom(
                            "browser-zoom-in",
                            IconName::Plus,
                            "Zoom in",
                            pane.zoom_pct < 200,
                            |pane, cx| pane.adjust_zoom(25, cx),
                        )),
                )
                .child(
                    zoom(
                        "browser-zoom-reset",
                        IconName::RefreshCw,
                        "Reset zoom",
                        pane.zoom_pct != 100,
                        BrowserPane::reset_zoom,
                    )
                    .rounded(px(6.0))
                    .bg(p.composer)
                    .border_1()
                    .border_color(p.hairline),
                ),
        );
    let view = cx.entity();
    let row = |id, label, run: fn(&mut BrowserPane, &mut Window, &mut Context<BrowserPane>)| {
        MenuRow::new(id, label)
            .build_focusable(0, &p)
            .on_click(picks(&view, run))
    };
    let find = row("browser-menu-find", "Find in page", |pane, window, cx| {
        pane.menu_open = false;
        if pane.find_open {
            pane.close_find_bar(window, cx);
        } else {
            pane.open_find_bar(window, cx);
        }
    });
    let device = MenuRow::new("browser-menu-device", "Device toolbar")
        .checked(pane.device_toolbar_open)
        .build_focusable(0, &p)
        .on_click(picks(&view, |pane: &mut BrowserPane, _, cx| {
            pane.device_toolbar_open = !pane.device_toolbar_open;
            pane.menu_open = false;
            cx.notify();
        }));
    let screenshot = row(
        "browser-menu-screenshot",
        "Take a screenshot",
        |pane, window, cx| {
            pane.menu_open = false;
            pane.enter_comment_mode(true, window, cx);
        },
    );
    let history = Some(BrowserSettingsTarget::History);
    let clear_data = Some(BrowserSettingsTarget::ClearData);
    let general = Some(BrowserSettingsTarget::General);
    let card = popover_surface(&p)
        .w(px(236.0))
        .p(px(4.0))
        .child(find)
        .child(menu_separator(&p))
        .child(zoom_row)
        .child(menu_separator(&p))
        .child(device)
        .child(screenshot)
        .child(menu_separator(&p))
        .child(settings_row(
            "browser-menu-passwords",
            "Passwords and autofill",
            None,
            &p,
            cx,
        ))
        .child(row("browser-menu-downloads", "Downloads", |pane, _, cx| {
            pane.open_downloads_popover(cx);
        }))
        .child(settings_row(
            "browser-menu-history",
            "History",
            history,
            &p,
            cx,
        ))
        .child(settings_row(
            "browser-menu-clear-data",
            "Clear browsing data…",
            clear_data,
            &p,
            cx,
        ))
        .child(menu_separator(&p))
        .child(row("browser-menu-new-tab", "New tab", |pane, _, cx| {
            pane.menu_open = false;
            pane.state
                .update(cx, |s, cx| s.open_new_browser_tab(None, cx));
            cx.notify();
        }))
        .child(row("browser-menu-console", "Console", |pane, _, cx| {
            pane.toggle_console_drawer(cx);
        }))
        .child(row(
            "browser-menu-pin",
            "Pin web app",
            BrowserPane::toggle_pin_form,
        ))
        .child(row("browser-menu-copy", "Copy URL", |pane, _, cx| {
            pane.copy_current_url(cx);
        }))
        .child(row("browser-menu-ext", "Open externally", |pane, _, cx| {
            let target = pane.active_url_or_input(cx);
            pane.open_external(target, cx);
        }))
        .child(settings_row(
            "browser-menu-settings",
            "Browser settings",
            general,
            &p,
            cx,
        ))
        .into_any_element();
    super::context_menu::dismiss_menu_popover(
        "browser-menu",
        with_menu_keys(
            div().absolute().top(px(44.0)).right(px(8.0)),
            &pane.menu_focus,
        ),
        card,
        |this| std::mem::take(&mut this.menu_open),
        cx,
    )
}

fn zoom_seg_btn(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    enabled: bool,
    p: SagePalette,
) -> Stateful<Div> {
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
        .menu_stop(label, &p)
        .when(enabled, |d| d.cursor_pointer().hover(|h| h.bg(p.row_hover)))
        .child(Icon::new(icon).size(px(12.0)).text_color(fg))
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
                        .debug_selector(|| "browser-save-pin".into())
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
    super::context_menu::dismiss_menu_popover(
        "browser-pin-form",
        div().absolute().top(px(44.0)).right(px(8.0)),
        card,
        |this| std::mem::take(&mut this.pin_form_open),
        cx,
    )
}
