//! Browser right-click Back/Forward history dropdown (`T3`, `P3-2`, ref `21-back-history.png`).

use gpui::{
    AnyElement, Context, Div, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    Stateful, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::Icon;
use gpui_component::tooltip::Tooltip;

use crate::popover::{popover_menu_row_shell, popover_surface, render_anchored_popover};
use crate::theme::SagePalette;

use super::super::BrowserPane;
use super::super::worker::WorkerCommand;

pub(in crate::browser) fn nav_icon_btn(
    id: &'static str,
    icon: impl Into<Icon>,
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
        .role(gpui::Role::Button)
        .aria_label(tip)
        .size(px(28.0))
        .flex_shrink_0()
        .rounded(px(7.0))
        .flex()
        .items_center()
        .justify_center()
        .tooltip(move |win, cx| Tooltip::new(tip).build(win, cx))
        .when(enabled, |d| d.cursor_pointer().hover(|h| h.bg(p.row_hover)))
        .child(icon.into().size(px(14.0)).text_color(fg))
}

pub(in crate::browser) fn dismiss_menu_popover(
    key: &'static str,
    anchor: gpui::Div,
    body: AnyElement,
    clear: fn(&mut BrowserPane) -> bool,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let ent = cx.entity();
    render_anchored_popover(
        key,
        anchor,
        body,
        move |cx| {
            ent.update(cx, |this, cx| {
                let was = clear(this);
                was.then(|| cx.notify());
                was
            })
        },
        cx,
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::browser) struct NavHistoryEntry {
    pub id: i64,
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone)]
pub(in crate::browser) struct NavHistoryMenu {
    pub forward: bool,
    pub entries: Vec<NavHistoryEntry>,
}

impl BrowserPane {
    pub(in crate::browser) fn open_nav_history_menu(
        &mut self,
        forward: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.mode.is_artifact_sandbox() && self.worker.is_some() {
            self.dismiss_pane_popovers(cx);
            if let Some(w) = &self.worker {
                w.submit_command(self.nav_seq, WorkerCommand::ListNavHistory { forward });
            }
        }
    }

    pub(in crate::browser) fn navigate_to_history_entry(
        &mut self,
        entry_id: i64,
        cx: &mut Context<Self>,
    ) {
        self.nav_history_menu = None;
        crate::popover::PopoverDismissRegistry::unregister("browser-nav-history", cx);
        self.nav.loading = true;
        self.sync_tab_meta(cx);
        self.submit_nav_cmd(WorkerCommand::GoToHistoryEntry(entry_id), cx);
    }
}

/// Renders the Back/Forward right-click history dropdown (`T3`, ref `21-back-history.png`).
pub(in crate::browser) fn render_nav_history_popover(
    menu: &NavHistoryMenu,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let rows: Vec<_> = menu
        .entries
        .iter()
        .take(12)
        .enumerate()
        .map(|(idx, item)| {
            let id = item.id;
            let label = if item.title.trim().is_empty() {
                super::super::omnibox_rules::format_display_url(&item.url, false)
            } else {
                item.title.clone()
            };
            popover_menu_row_shell(SharedString::from(format!("browser-nav-hist-{idx}")), &p)
                .child(super::super::favicons::render_site_favicon(
                    Some(&item.url),
                    14.0,
                    p.text_muted,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(p.text_primary)
                        .child(label),
                )
                .on_click(cx.listener(move |t, _, _, cx| t.navigate_to_history_entry(id, cx)))
        })
        .collect();
    if rows.is_empty() {
        return div().into_any_element();
    }
    let card = popover_surface(&p)
        .debug_selector(|| "browser-nav-history-popover".into())
        .w(px(260.0))
        .max_h(px(280.0))
        .p(px(4.0))
        .gap(px(2.0))
        .children(rows);
    dismiss_menu_popover(
        "browser-nav-history",
        div()
            .absolute()
            .top(px(44.0))
            .left(px(if menu.forward { 36.0 } else { 8.0 })),
        card.into_any_element(),
        |this| this.nav_history_menu.take().is_some(),
        cx,
    )
}
