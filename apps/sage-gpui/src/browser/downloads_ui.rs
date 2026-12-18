//! Browser Downloads toolbar button, anchored popover, and row rendering (`BP-8`, `P3-12`).

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px, relative, svg,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::popover::popover_surface;
use crate::state::BrowserSettingsTarget;
use crate::theme::SagePalette;

use super::BrowserPane;
use super::downloads::{
    DownloadRowSnapshot, DownloadRowState, active_download_progress_pct,
    browser_downloads_snapshot, has_any_downloads, has_unseen_downloads, mark_downloads_seen,
};
use super::downloads_actions::{
    cancel_download, clear_finished_downloads, discard_dangerous_download, keep_dangerous_download,
    open_download, remove_download, retry_download, show_download_in_folder,
};
use crate::ui::toast;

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
    if progress_pct.is_none() && !unseen && !pane.downloads_open && !has_any_downloads() {
        return None;
    }
    Some(
        super::context_menu::nav_icon_btn(
            "browser-downloads-trigger",
            AssetIcon::Download,
            "Downloads",
            true,
            p,
        )
        .relative()
        .when(pane.downloads_open, |d| d.bg(p.row_hover))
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
    super::context_menu::dismiss_menu_popover(
        "browser-downloads",
        div().absolute().top(px(44.0)).right(px(8.0)),
        card,
        |this| std::mem::take(&mut this.downloads_open),
        cx,
    )
}

fn format_bytes(bytes: u64) -> String {
    let b = bytes as f64;
    for (unit, label, dec) in [
        (1073741824.0, "GB", 1),
        (1048576.0, "MB", 1),
        (1024.0, "KB", 0),
    ] {
        if b >= unit {
            return format!("{:.*} {label}", dec, b / unit);
        }
    }
    format!("{bytes} B")
}

fn download_row_subtitle(row: &DownloadRowSnapshot) -> String {
    match row.state {
        DownloadRowState::InProgress => match row.total_bytes.filter(|&t| t > 0) {
            Some(total) => format!(
                "{}{} / {}",
                if row.saving { "Saving · " } else { "" },
                format_bytes(row.received_bytes),
                format_bytes(total)
            ),
            None if row.saving => "Saving…".to_owned(),
            None => format!("Downloading · {}", format_bytes(row.received_bytes)),
        },
        DownloadRowState::AwaitingDangerousDecision => {
            "This file type can harm your computer".to_owned()
        }
        DownloadRowState::AwaitingSaveLocation => "Choose where to save…".to_owned(),
        DownloadRowState::Completed if row.file_missing => "Removed".to_owned(),
        DownloadRowState::Completed => format!("Completed · {}", format_bytes(row.received_bytes)),
        DownloadRowState::Canceled => "Canceled".to_owned(),
        DownloadRowState::Interrupted => "Interrupted".to_owned(),
        DownloadRowState::Error => row.error.clone().unwrap_or_else(|| "Failed".to_owned()),
    }
}

fn run_dl_res(id: u64, f: fn(u64) -> Result<(), String>, cx: &mut Context<BrowserPane>) {
    cx.spawn(async move |pane, cx| {
        let res = cx.background_executor().spawn(async move { f(id) }).await;
        let _ = pane.update(cx, |this, cx| {
            if let Err(err) = res {
                toast(&this.state, err, true, cx);
            }
            cx.notify();
        });
    })
    .detach();
}

fn render_download_row(
    row: DownloadRowSnapshot,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let id = row.id;
    let subtitle = download_row_subtitle(&row);
    let progress_pct = (row.state == DownloadRowState::InProgress)
        .then_some(row.total_bytes)
        .flatten()
        .filter(|&t| t > 0)
        .map(|t| (row.received_bytes as f32 / t as f32).clamp(0.0, 1.0));
    let can_open = row.state == DownloadRowState::Completed
        && !row.file_missing
        && !row.dangerous
        && row
            .final_path
            .as_deref()
            .is_some_and(crate::file_actions::is_safe_external_open_path);
    let mut btns: Vec<AnyElement> = Vec::new();
    let mk_bool = |tag: &str, label: &'static str, danger: bool, f: fn(u64) -> bool| {
        pill_btn(format!("dl-{tag}-{id}"), label, danger, p)
            .on_click(cx.listener(move |_, _, _, cx| {
                f(id);
                cx.notify();
            }))
            .into_any_element()
    };
    let mk_res = |tag: &str, label: &'static str, f: fn(u64) -> Result<(), String>| {
        pill_btn(format!("dl-{tag}-{id}"), label, false, p)
            .on_click(cx.listener(move |_, _, _, cx| run_dl_res(id, f, cx)))
            .into_any_element()
    };
    match row.state {
        DownloadRowState::InProgress | DownloadRowState::AwaitingSaveLocation => {
            btns.push(mk_bool("cancel", "Cancel", false, cancel_download));
        }
        DownloadRowState::AwaitingDangerousDecision => {
            btns.push(mk_bool(
                "discard",
                "Discard",
                true,
                discard_dangerous_download,
            ));
            btns.push(mk_res("keep", "Keep", keep_dangerous_download));
        }
        DownloadRowState::Completed => {
            if can_open {
                btns.push(mk_res("open", "Open", open_download));
            }
            if !row.file_missing {
                btns.push(mk_res("reveal", "Show in folder", show_download_in_folder));
            }
            btns.push(mk_bool("remove", "Remove", false, remove_download));
        }
        DownloadRowState::Canceled | DownloadRowState::Interrupted | DownloadRowState::Error => {
            if row.retryable {
                btns.push(mk_res("retry", "Retry", retry_download));
            }
            btns.push(mk_bool("remove", "Remove", false, remove_download));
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
        .child(
            h_flex()
                .items_center()
                .gap(px(4.0))
                .mt(px(4.0))
                .children(btns),
        )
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
        .bg(p.card)
        .text_size(px(11.0))
        .text_color(fg)
        .cursor_pointer()
        .hover(move |h| h.bg(p.row_hover))
        .child(label)
}
