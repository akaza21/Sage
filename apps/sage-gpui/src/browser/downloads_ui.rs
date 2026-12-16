//! Browser Downloads toolbar button and anchored popover (`BP-8`, `BROWSER-PARITY-SPEC.md` d10).

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px, relative, svg,
};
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
    cancel_download, clear_finished_downloads, format_bytes, open_download, remove_download,
    show_download_in_folder,
};
use super::downloads_ops::{discard_dangerous_download, keep_dangerous_download};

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
            .on_click(cx.listener(|this, _, _, cx| {
                this.downloads_open = !this.downloads_open;
                if this.downloads_open {
                    mark_downloads_seen();
                }
                this.menu_open = false;
                this.autofill_open = false;
                this.omnibox.site_info_open = false;
                cx.notify();
            }))
            .when_some(progress_pct, |d, pct| {
                let fill_path: SharedString = format!("ring/fill-{pct}.svg").into();
                d.child(
                    svg()
                        .path("ring/track.svg")
                        .size(px(22.0))
                        .text_color(p.hairline_strong)
                        .absolute(),
                )
                .child(
                    svg()
                        .path(fill_path)
                        .size(px(22.0))
                        .text_color(p.accent)
                        .absolute(),
                )
            })
            .child(Icon::new(AssetIcon::Download).size(px(14.0)).text_color(
                if pane.downloads_open || progress_pct.is_some() {
                    p.text_primary
                } else {
                    p.text_secondary
                },
            ))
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
    let anchor = div().absolute().top(px(44.0)).right(px(8.0));
    render_anchored_popover(
        "browser-downloads",
        anchor,
        card,
        move |cx| {
            dismiss_ent.update(cx, |this, cx| {
                if std::mem::take(&mut this.downloads_open) {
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

fn render_download_row(
    row: DownloadRowSnapshot,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let id = row.id;
    let subtitle = match row.state {
        DownloadRowState::InProgress => match row.total_bytes {
            Some(total) if total > 0 => {
                format!(
                    "{} / {}",
                    format_bytes(row.received_bytes),
                    format_bytes(total)
                )
            }
            _ => format!("Downloading · {}", format_bytes(row.received_bytes)),
        },
        DownloadRowState::AwaitingDangerousDecision => {
            "This file type can harm your computer".to_owned()
        }
        DownloadRowState::AwaitingSaveLocation => "Choose where to save…".to_owned(),
        DownloadRowState::Completed => {
            format!("Completed · {}", format_bytes(row.received_bytes))
        }
        DownloadRowState::Canceled => "Canceled".to_owned(),
        DownloadRowState::Interrupted => "Interrupted".to_owned(),
        DownloadRowState::Error => row.error.unwrap_or_else(|| "Failed".to_owned()),
    };
    let progress_pct = match (row.state, row.total_bytes) {
        (DownloadRowState::InProgress, Some(total)) if total > 0 => {
            Some((row.received_bytes as f32 / total as f32).clamp(0.0, 1.0))
        }
        _ => None,
    };
    let can_open = row.state == DownloadRowState::Completed
        && !row.dangerous
        && row
            .final_path
            .as_deref()
            .is_some_and(crate::file_actions::is_safe_external_open_path);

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
                .child(
                    pill_btn(format!("dl-keep-{id}"), "Keep", false, p)
                        .debug_selector(move || format!("dl-keep-{id}"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Err(err) = keep_dangerous_download(id) {
                                this.state.update(cx, |s, cx| {
                                    s.push_toast(err, true);
                                    cx.notify();
                                });
                            }
                            cx.notify();
                        })),
                );
        }
        DownloadRowState::Completed => {
            if can_open {
                actions = actions.child(
                    pill_btn(format!("dl-open-{id}"), "Open", false, p)
                        .debug_selector(move || format!("dl-open-{id}"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Err(err) = open_download(id) {
                                this.state.update(cx, |s, cx| {
                                    s.push_toast(err, true);
                                    cx.notify();
                                });
                            }
                        })),
                );
            }
            actions = actions
                .child(
                    pill_btn(format!("dl-reveal-{id}"), "Show in folder", false, p)
                        .debug_selector(move || format!("dl-reveal-{id}"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Err(err) = show_download_in_folder(id) {
                                this.state.update(cx, |s, cx| {
                                    s.push_toast(err, true);
                                    cx.notify();
                                });
                            }
                        })),
                )
                .child(
                    pill_btn(format!("dl-remove-{id}"), "Remove", false, p).on_click(cx.listener(
                        move |_, _, _, cx| {
                            remove_download(id);
                            cx.notify();
                        },
                    )),
                );
        }
        DownloadRowState::Canceled | DownloadRowState::Interrupted | DownloadRowState::Error => {
            actions = actions.child(
                pill_btn(format!("dl-remove-{id}"), "Remove", false, p).on_click(cx.listener(
                    move |_, _, _, cx| {
                        remove_download(id);
                        cx.notify();
                    },
                )),
            );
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
    div()
        .id(id.into())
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
