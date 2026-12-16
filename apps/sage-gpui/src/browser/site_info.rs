//! Anchored address-bar site-info popover (`BP-7`): origin, connection security,
//! per-site "Cookies and site data: Clear" + reload, and quick link to Browser settings.

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::popover::{popover_menu_row, popover_surface, render_anchored_popover};
use crate::state::SettingsSection;
use crate::theme::SagePalette;

use super::BrowserPane;
use super::clear_data::{clear_site_data_for_origin, origin_of_url};
use super::omnibox::{UrlSecurityKind, url_security_kind};

pub(super) fn render_site_info_popover(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let origin = pane.current_url.as_deref().and_then(origin_of_url);
    let sec = if matches!(pane.surface, super::EngineSurface::Error(_))
        || matches!(&pane.surface, super::EngineSurface::Live(f) if f.is_error_page)
    {
        UrlSecurityKind::Failed
    } else {
        url_security_kind(pane.current_url.as_deref())
    };
    let (sec_icon, sec_color, sec_label) = match sec {
        UrlSecurityKind::SecureHttps => (
            Icon::new(AssetIcon::Lock)
                .size(px(13.0))
                .text_color(p.success),
            p.success,
            "Connection is secure (HTTPS)",
        ),
        UrlSecurityKind::Loopback => (
            Icon::new(IconName::Globe)
                .size(px(13.0))
                .text_color(p.text_secondary),
            p.text_secondary,
            "Local development server",
        ),
        UrlSecurityKind::InsecureHttp => (
            Icon::new(IconName::TriangleAlert)
                .size(px(13.0))
                .text_color(p.warning),
            p.warning,
            "Connection is not secure (HTTP)",
        ),
        UrlSecurityKind::Failed => (
            Icon::new(IconName::CircleAlert)
                .size(px(13.0))
                .text_color(p.text_muted),
            p.text_muted,
            "Could not connect to this site",
        ),
        UrlSecurityKind::Empty => (
            Icon::new(IconName::Globe)
                .size(px(13.0))
                .text_color(p.text_muted),
            p.text_muted,
            "New tab",
        ),
    };
    let origin_display = origin
        .clone()
        .unwrap_or_else(|| "No active site".to_owned());

    let card = popover_surface(&p)
        .debug_selector(|| "browser-site-info".into())
        .w(px(272.0))
        .p(px(8.0))
        .gap(px(6.0))
        .child(
            v_flex()
                .px(px(6.0))
                .py(px(4.0))
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_semibold()
                        .text_color(p.text_primary)
                        .truncate()
                        .child(origin_display),
                )
                .child(
                    h_flex().items_center().gap(px(6.0)).child(sec_icon).child(
                        div()
                            .text_size(px(11.5))
                            .text_color(sec_color)
                            .child(sec_label),
                    ),
                ),
        )
        .child(div().h(px(1.0)).mx(px(4.0)).bg(p.hairline))
        .when_some(origin, |card, origin_str| {
            let clear_origin = origin_str.clone();
            let hover_bg = p.row_hover;
            card.child(
                h_flex()
                    .px(px(6.0))
                    .py(px(4.0))
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(p.text_body)
                                    .child("Cookies and site data"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(p.text_muted)
                                    .child("Clears sign-in and reloads this site"),
                            ),
                    )
                    .child(
                        div()
                            .id("browser-site-clear-data")
                            .debug_selector(|| "browser-site-clear-data".into())
                            .px(px(9.0))
                            .py(px(3.5))
                            .rounded(px(6.0))
                            .bg(p.composer)
                            .border_1()
                            .border_color(p.hairline_strong)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .text_size(px(11.5))
                            .font_medium()
                            .text_color(p.danger)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.clear_current_site_data(clear_origin.clone(), window, cx);
                            }))
                            .child("Clear"),
                    ),
            )
            .child(div().h(px(1.0)).mx(px(4.0)).bg(p.hairline))
        })
        .child(
            popover_menu_row(
                "browser-site-open-settings",
                Some(IconName::Settings2),
                "Browser data & history settings…",
                false,
                &p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.omnibox.site_info_open = false;
                this.state.update(cx, |s, cx| {
                    s.open_settings_section(SettingsSection::Browser, cx)
                });
                cx.notify();
            })),
        )
        .into_any_element();

    let dismiss_ent = cx.entity();
    let anchor = div().absolute().top(px(44.0)).left(px(110.0));
    render_anchored_popover(
        "browser-site-info",
        anchor,
        card,
        move |cx| {
            dismiss_ent.update(cx, |this, cx| {
                if std::mem::take(&mut this.omnibox.site_info_open) {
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

pub(super) fn render_pane_popovers(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> Vec<AnyElement> {
    let mut out = Vec::new();
    if pane.menu_open {
        out.push(super::menu::render_browser_menu(pane, p, cx));
    }
    if pane.pin_form_open {
        out.push(super::menu::render_pin_app_popover(pane, p, cx));
    }
    if pane.downloads_open {
        out.push(super::downloads_ui::render_downloads_popover(pane, p, cx));
    }
    if pane.autofill_open {
        out.push(super::autofill::render_autofill_popover(pane, p, cx));
    }
    if pane.omnibox.site_info_open {
        out.push(render_site_info_popover(pane, p, cx));
    }
    if pane.omnibox.open && !pane.omnibox.suggestions.is_empty() {
        out.push(super::omnibox::render_omnibox_suggestions(pane, p, cx));
    }
    if let Some(menu) = &pane.nav_history_menu {
        out.push(super::context_menu::render_nav_history_popover(menu, p, cx));
    }
    if let Some(menu) = &pane.page_context_menu {
        out.push(super::context_menu::render_page_context_menu(
            pane, menu, p, cx,
        ));
    }
    out
}

impl BrowserPane {
    pub(super) fn dismiss_pane_popovers(&mut self, cx: &mut Context<Self>) -> bool {
        let mut closed = false;
        if std::mem::take(&mut self.omnibox.site_info_open) {
            crate::popover::PopoverDismissRegistry::unregister("browser-site-info", cx);
            closed = true;
        }
        if std::mem::take(&mut self.menu_open) {
            crate::popover::PopoverDismissRegistry::unregister("browser-menu", cx);
            closed = true;
        }
        if std::mem::take(&mut self.pin_form_open) {
            crate::popover::PopoverDismissRegistry::unregister("browser-pin-form", cx);
            closed = true;
        }
        if std::mem::take(&mut self.downloads_open) {
            crate::popover::PopoverDismissRegistry::unregister("browser-downloads", cx);
            closed = true;
        }
        if std::mem::take(&mut self.autofill_open) {
            crate::popover::PopoverDismissRegistry::unregister("browser-autofill", cx);
            closed = true;
        }
        if std::mem::take(&mut self.omnibox.open) {
            crate::popover::PopoverDismissRegistry::unregister("browser-omnibox", cx);
            closed = true;
        }
        if self.nav_history_menu.take().is_some() {
            crate::popover::PopoverDismissRegistry::unregister("browser-nav-history", cx);
            closed = true;
        }
        if self.page_context_menu.take().is_some() {
            crate::popover::PopoverDismissRegistry::unregister("browser-page-context", cx);
            closed = true;
        }
        if closed {
            cx.notify();
        }
        closed
    }

    pub(super) fn handle_pane_escape(
        &mut self,
        ev: &gpui::KeyDownEvent,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        if !ev.keystroke.key.eq_ignore_ascii_case("escape") {
            return;
        }
        if self.dismiss_pane_popovers(cx) {
            cx.stop_propagation();
            return;
        }
        if self.comment_mode {
            self.exit_comment_mode(cx);
            cx.stop_propagation();
            return;
        }
        if self.find_open {
            self.close_find_bar(window, cx);
            cx.stop_propagation();
            return;
        }
        if self.nav.loading || matches!(self.surface, super::EngineSurface::BlankPage) {
            self.stop_loading(cx);
            cx.stop_propagation();
        }
    }

    pub(super) fn clear_current_site_data(
        &mut self,
        origin: String,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        self.omnibox.site_info_open = false;
        let reload_after = self.is_live();
        let history = self.state.read(cx).runtime.browsing_history();
        let origin_bg = origin.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let out = clear_site_data_for_origin(&origin_bg);
                    if out.is_ok() {
                        let _ = history.remove_favicon(&origin_bg);
                    }
                    out
                })
                .await;
            let _ = this.update_in(cx, |pane, window, cx| {
                super::favicons::flush_dropped_favicons(cx);
                match res {
                    Ok(_) => {
                        if reload_after {
                            pane.reload_page(window, cx);
                        }
                        pane.toast(format!("Cleared site data for {origin}"), false, cx);
                    }
                    Err(err) => pane.toast(err, true, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
