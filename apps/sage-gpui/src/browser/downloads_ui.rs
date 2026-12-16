//! Browser Downloads toolbar button and anchored popover (`BP-8`, `BROWSER-PARITY-SPEC.md` d10).

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px, relative, svg,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::popover::{popover_surface, render_anchored_popover};
use crate::state::BrowserSettingsTarget;
use crate::theme::SagePalette;

use super::BrowserPane;
use super::downloads::{
    DownloadRowSnapshot, DownloadRowState, active_download_progress_pct,
    browser_downloads_snapshot, has_unseen_downloads, mark_downloads_seen,
};
use super::downloads_actions::{
    can_open_download_row, cancel_download, clear_finished_downloads, discard_dangerous_download,
    download_progress_pct, download_row_subtitle, keep_dangerous_download, open_download,
    remove_download, retry_download, show_download_in_folder,
};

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
                let fill: SharedString = format!("ring/fill-{pct}.svg").into();
                d.child(
                    svg()
                        .path("ring/track.svg")
                        .size(px(22.0))
                        .text_color(p.hairline_strong)
                        .absolute(),
                )
                .child(
                    svg()
                        .path(fill)
                        .size(px(22.0))
                        .text_color(p.accent)
                        .absolute(),
                )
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
        matches!(
            r.state,
            DownloadRowState::Completed
                | DownloadRowState::Canceled
                | DownloadRowState::Interrupted
                | DownloadRowState::Error
        )
    });

    let mut list = v_flex()
        .id("browser-downloads-list")
        .w_full()
        .gap(px(4.0))
        .max_h(px(340.0))
        .overflow_y_scroll();
    if rows.is_empty() {
        list = list.child(
            div()
                .px(px(10.0))
                .py(px(18.0))
                .text_size(px(12.0))
                .text_color(p.text_muted)
                .child("No downloads yet."),
        );
    } else {
        for row in rows {
            list = list.child(render_download_row(row, p, cx));
        }
    }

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

fn push_download_err(pane: &mut BrowserPane, err: String, cx: &mut Context<BrowserPane>) {
    pane.state.update(cx, |s, cx| {
        s.push_toast(err, true);
        cx.notify();
    });
}

fn render_download_row(
    row: DownloadRowSnapshot,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let id = row.id;
    let subtitle = download_row_subtitle(&row);
    let progress_pct = download_progress_pct(&row);
    let can_open = can_open_download_row(&row);

    let remove_btn = |cx: &mut Context<BrowserPane>| {
        pill_btn(format!("dl-remove-{id}"), "Remove", false, p).on_click(cx.listener(
            move |_, _, _, cx| {
                remove_download(id);
                cx.notify();
            },
        ))
    };
    let action_btn = |btn_id: String,
                      label: &'static str,
                      cx: &mut Context<BrowserPane>,
                      f: fn(u64) -> Result<(), String>| {
        let dbg = btn_id.clone();
        pill_btn(btn_id, label, false, p)
            .debug_selector(move || dbg.clone())
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Err(err) = f(id) {
                    push_download_err(this, err, cx);
                }
                cx.notify();
            }))
    };
    let mut actions = h_flex().items_center().gap(px(4.0)).mt(px(4.0));
    match row.state {
        DownloadRowState::InProgress | DownloadRowState::AwaitingSaveLocation => {
            actions = actions.child(
                pill_btn(format!("dl-cancel-{id}"), "Cancel", false, p).on_click(cx.listener(
                    move |_, _, _, cx| {
                        cancel_download(id);
                        cx.notify();
                    },
                )),
            );
        }
        DownloadRowState::AwaitingDangerousDecision => {
            actions = actions
                .child(
                    pill_btn(format!("dl-discard-{id}"), "Discard", true, p)
                        .debug_selector(move || format!("dl-discard-{id}"))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            discard_dangerous_download(id);
                            cx.notify();
                        })),
                )
                .child(action_btn(
                    format!("dl-keep-{id}"),
                    "Keep",
                    cx,
                    keep_dangerous_download,
                ));
        }
        DownloadRowState::Completed => {
            if can_open {
                actions = actions.child(action_btn(
                    format!("dl-open-{id}"),
                    "Open",
                    cx,
                    open_download,
                ));
            }
            if !row.file_missing {
                actions = actions.child(action_btn(
                    format!("dl-reveal-{id}"),
                    "Show in folder",
                    cx,
                    show_download_in_folder,
                ));
            }
            actions = actions.child(remove_btn(cx));
        }
        DownloadRowState::Canceled | DownloadRowState::Interrupted | DownloadRowState::Error => {
            if row.retryable {
                actions = actions.child(action_btn(
                    format!("dl-retry-{id}"),
                    "Retry",
                    cx,
                    retry_download,
                ));
            }
            actions = actions.child(remove_btn(cx));
        }
    }

    let sub_color = match row.state {
        DownloadRowState::AwaitingDangerousDecision | DownloadRowState::Error => p.danger,
        _ => p.text_muted,
    };

    v_flex()
        .w_full()
        .px(px(8.0))
        .py(px(6.0))
        .rounded(px(6.0))
        .bg(p.composer)
        .border_1()
        .border_color(p.hairline)
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(6.0))
                .child(
                    Icon::new(
                        if row.state == DownloadRowState::AwaitingDangerousDecision {
                            IconName::TriangleAlert
                        } else {
                            IconName::File
                        },
                    )
                    .size(px(13.0))
                    .text_color(sub_color),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_primary)
                        .child(row.file_name),
                ),
        )
        .child(
            div()
                .mt(px(2.0))
                .text_size(px(11.0))
                .text_color(sub_color)
                .child(subtitle),
        )
        .when_some(progress_pct, |d, pct| {
            d.child(
                div()
                    .mt(px(4.0))
                    .w_full()
                    .h(px(3.0))
                    .rounded_full()
                    .bg(p.hairline)
                    .child(div().h_full().w(relative(pct)).rounded_full().bg(p.accent)),
            )
        })
        .child(actions)
        .into_any_element()
}

fn pill_btn(
    id: impl Into<SharedString>,
    label: &'static str,
    danger: bool,
    p: SagePalette,
) -> gpui::Stateful<gpui::Div> {
    let fg = if danger { p.danger } else { p.text_secondary };
    let id: SharedString = id.into();
    let dbg = id.to_string();
    div()
        .id(id)
        .debug_selector(move || dbg.clone())
        .px(px(7.0))
        .py(px(2.0))
        .rounded(px(5.0))
        .border_1()
        .border_color(p.hairline)
        .text_size(px(11.0))
        .text_color(fg)
        .cursor_pointer()
        .hover(move |h| h.bg(p.row_hover))
        .child(label)
}
