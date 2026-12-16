//! Browser Downloads toolbar button and anchored popover shell (`BP-8`, `P3-12`).

mod row;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px, svg,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::popover::{popover_surface, render_anchored_popover};
use crate::state::BrowserSettingsTarget;
use crate::theme::SagePalette;

use super::BrowserPane;
use super::downloads::{
    DownloadRowState, active_download_progress_pct, browser_downloads_snapshot,
    has_unseen_downloads, mark_downloads_seen,
};
use super::downloads_actions::clear_finished_downloads;
use row::{pill_btn, render_download_row};

impl BrowserPane {
    /// Reliably opens the Downloads popover from `⋯ -> Downloads` (`M2`/`KK19`), clearing any
    /// stale dismiss marker or open sibling popovers.
    pub(super) fn open_downloads_popover(&mut self, cx: &mut Context<Self>) {
        self.dismiss_pane_popovers(cx);
        crate::popover::PopoverDismissRegistry::clear_outside_dismiss(cx);
        self.downloads_open = true;
        mark_downloads_seen();
        cx.notify();
    }
}

pub(super) fn render_downloads_toolbar_button(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> Option<AnyElement> {
    let progress_pct = active_download_progress_pct();
    let unseen = has_unseen_downloads();
    if progress_pct.is_none() && !unseen && !pane.downloads_open {
        return None;
    }
    let icon_color = if pane.downloads_open || progress_pct.is_some() {
        p.text_primary
    } else {
        p.text_secondary
    };
    Some(
        div()
            .id("browser-downloads-trigger")
            .debug_selector(|| "browser-downloads-trigger".into())
            .relative()
            .size(px(28.0))
            .flex_shrink_0()
            .rounded(px(7.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(pane.downloads_open, |d| d.bg(p.row_hover))
            .hover(move |h| h.bg(p.row_hover))
            .tooltip(|win, cx| Tooltip::new("Downloads").build(win, cx))
            .on_click(cx.listener(|this, _, win, cx| {
                let open = crate::popover::PopoverDismissRegistry::should_open_on_toggle(
                    "browser-downloads",
                    this.downloads_open,
                    win,
                    cx,
                );
                this.dismiss_pane_popovers(cx);
                this.downloads_open = open;
                if open {
                    mark_downloads_seen();
                }
                cx.notify();
            }))
            .when_some(progress_pct, |d, pct| {
                let ring = |path: SharedString, color| {
                    svg().path(path).size(px(22.0)).text_color(color).absolute()
                };
                d.child(ring(
                    SharedString::from(crate::theme_icons::context_ring_track_svg_path()),
                    p.hairline_strong,
                ))
                .child(ring(
                    crate::theme_icons::context_ring_fill_svg_path(pct),
                    p.accent,
                ))
            })
            .child(
                Icon::new(AssetIcon::Download)
                    .size(px(14.0))
                    .text_color(icon_color),
            )
            .when(
                unseen && progress_pct.is_none() && !pane.downloads_open,
                |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(4.0))
                            .right(px(4.0))
                            .size(px(5.0))
                            .rounded_full()
                            .bg(p.accent),
                    )
                },
            )
            .into_any_element(),
    )
}

pub(super) fn render_downloads_popover(
    _pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let rows = browser_downloads_snapshot();
    let has_finished = rows.iter().any(|r| {
        !matches!(
            r.state,
            DownloadRowState::InProgress
                | DownloadRowState::AwaitingDangerousDecision
                | DownloadRowState::AwaitingSaveLocation
        )
    });

    let list = v_flex()
        .id("browser-downloads-list")
        .w_full()
        .gap(px(4.0))
        .max_h(px(340.0))
        .overflow_y_scroll()
        .when(rows.is_empty(), |l| {
            l.child(
                div()
                    .px(px(10.0))
                    .py(px(18.0))
                    .text_size(px(12.0))
                    .text_color(p.text_muted)
                    .child("No downloads yet."),
            )
        })
        .children(rows.into_iter().map(|row| render_download_row(row, p, cx)));

    let header =
        h_flex()
            .w_full()
            .px(px(8.0))
            .py(px(6.0))
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(p.hairline)
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_primary)
                    .child("Downloads"),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.0))
                    .when(has_finished, |d| {
                        d.child(pill_btn("browser-dl-clear", "Clear", false, p).on_click(
                            cx.listener(|_, _, _, cx| {
                                clear_finished_downloads();
                                cx.notify();
                            }),
                        ))
                    })
                    .child(
                        pill_btn("browser-dl-settings", "Settings", false, p).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.downloads_open = false;
                                crate::popover::PopoverDismissRegistry::unregister(
                                    "browser-downloads",
                                    cx,
                                );
                                this.state.update(cx, |s, cx| {
                                    s.open_browser_settings(BrowserSettingsTarget::General, cx)
                                });
                                cx.notify();
                            }),
                        ),
                    ),
            );

    let card = popover_surface(&p)
        .w(px(320.0))
        .p(px(4.0))
        .debug_selector(|| "browser-downloads-popover".into())
        .child(header)
        .child(list)
        .into_any_element();
    let dismiss_ent = cx.entity();
    render_anchored_popover(
        "browser-downloads",
        div().absolute().top(px(44.0)).right(px(8.0)),
        card,
        move |cx| {
            dismiss_ent.update(cx, |this, cx| {
                let was = std::mem::take(&mut this.downloads_open);
                if was {
                    cx.notify();
                }
                was
            })
        },
        cx,
    )
}
