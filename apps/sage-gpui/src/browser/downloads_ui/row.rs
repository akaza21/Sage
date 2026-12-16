//! Single download row rendering and UI presentation formatting (`BP-8`, `P3-12`).

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};

use crate::theme::SagePalette;

use super::super::BrowserPane;
use super::super::downloads::{DownloadRowSnapshot, DownloadRowState};
use super::super::downloads_actions::{
    cancel_download, discard_dangerous_download, keep_dangerous_download, open_download,
    remove_download, retry_download, show_download_in_folder,
};

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn download_row_subtitle(row: &DownloadRowSnapshot) -> String {
    match row.state {
        DownloadRowState::InProgress if row.saving => match row.total_bytes {
            Some(total) if total > 0 => format!(
                "Saving · {} / {}",
                format_bytes(row.received_bytes),
                format_bytes(total)
            ),
            _ => "Saving…".to_owned(),
        },
        DownloadRowState::InProgress => match row.total_bytes {
            Some(total) if total > 0 => format!(
                "{} / {}",
                format_bytes(row.received_bytes),
                format_bytes(total)
            ),
            _ => format!("Downloading · {}", format_bytes(row.received_bytes)),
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

fn download_progress_pct(row: &DownloadRowSnapshot) -> Option<f32> {
    match (row.state, row.total_bytes) {
        (DownloadRowState::InProgress, Some(total)) if total > 0 => {
            Some((row.received_bytes as f32 / total as f32).clamp(0.0, 1.0))
        }
        _ => None,
    }
}

fn can_open_download_row(row: &DownloadRowSnapshot) -> bool {
    row.state == DownloadRowState::Completed
        && !row.file_missing
        && !row.dangerous
        && row
            .final_path
            .as_deref()
            .is_some_and(crate::file_actions::is_safe_external_open_path)
}

fn run_dl_res(
    this: &mut BrowserPane,
    id: u64,
    off_thread: bool,
    f: fn(u64) -> Result<(), String>,
    cx: &mut Context<BrowserPane>,
) {
    if off_thread {
        cx.spawn(async move |pane, cx| {
            let res = cx.background_executor().spawn(async move { f(id) }).await;
            let _ = pane.update(cx, |this, cx| {
                if let Err(err) = res {
                    this.toast(err, true, cx);
                }
                cx.notify();
            });
        })
        .detach();
    } else {
        if let Err(err) = f(id) {
            this.toast(err, true, cx);
        }
        cx.notify();
    }
}

pub(super) fn render_download_row(
    row: DownloadRowSnapshot,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let id = row.id;
    let subtitle = download_row_subtitle(&row);
    let progress_pct = download_progress_pct(&row);
    let can_open = can_open_download_row(&row);
    let mut btns: Vec<AnyElement> = Vec::new();
    let mk_bool = |tag: &str, label: &'static str, danger: bool, f: fn(u64) -> bool| {
        pill_btn(format!("dl-{tag}-{id}"), label, danger, p)
            .on_click(cx.listener(move |_, _, _, cx| {
                f(id);
                cx.notify();
            }))
            .into_any_element()
    };
    let mk_res = |tag: &str, label: &'static str, off: bool, f: fn(u64) -> Result<(), String>| {
        pill_btn(format!("dl-{tag}-{id}"), label, false, p)
            .on_click(cx.listener(move |this, _, _, cx| run_dl_res(this, id, off, f, cx)))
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
            btns.push(mk_res("keep", "Keep", false, keep_dangerous_download));
        }
        DownloadRowState::Completed => {
            if can_open {
                btns.push(mk_res("open", "Open", true, open_download));
            }
            if !row.file_missing {
                btns.push(mk_res(
                    "reveal",
                    "Show in folder",
                    true,
                    show_download_in_folder,
                ));
            }
            btns.push(mk_bool("remove", "Remove", false, remove_download));
        }
        DownloadRowState::Canceled | DownloadRowState::Interrupted | DownloadRowState::Error => {
            if row.retryable {
                btns.push(mk_res("retry", "Retry", false, retry_download));
            }
            btns.push(mk_bool("remove", "Remove", false, remove_download));
        }
    }
    let actions = h_flex()
        .items_center()
        .gap(px(4.0))
        .mt(px(4.0))
        .children(btns);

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

pub(super) fn pill_btn(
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
