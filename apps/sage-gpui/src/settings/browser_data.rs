//! Settings > Browser Privacy ("Clear browsing data…") modal and state (`BP-7`).
//!
//! Keeps cookies & cache checkboxes disabled with an explicit explanation whenever
//! a non-All-time range is selected (`BROWSER-PARITY-SPEC.md` d3/e11).

use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex, input::InputState, v_flex};
use sage_workbench_store::Visit;

use super::SettingsView;
use super::ui::{action_button, card_row, card_section, divider, linear_card, setting_row};
use crate::browser::ClearTimeRange;
use crate::theme::SagePalette;

pub(super) struct BrowserDataState {
    pub clear_modal_open: bool,
    pub pending_focus_history_search: bool,
    pub clear_range: ClearTimeRange,
    pub clear_history: bool,
    pub clear_cookies: bool,
    pub clear_cache: bool,
    pub clear_downloads: bool,
    pub clear_busy: bool,
    pub history_search_input: Entity<InputState>,
    pub history_rows: Vec<Visit>,
    pub history_loaded: bool,
    pub history_loading: bool,
    pub history_loading_started: Option<std::time::Instant>,
    pub history_delay_task: Option<Task<()>>,
    pub pinned_loading_started: Option<std::time::Instant>,
    pub pinned_delay_task: Option<Task<()>>,
    pub history_task: Option<Task<()>>,
    pub clear_task: Option<Task<()>>,
}

impl BrowserDataState {
    pub(super) fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let history_search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search browsing history…"));
        Self {
            clear_modal_open: false,
            pending_focus_history_search: false,
            clear_range: ClearTimeRange::AllTime,
            clear_history: true,
            clear_cookies: true,
            clear_cache: true,
            clear_downloads: true,
            clear_busy: false,
            history_search_input,
            history_rows: Vec::new(),
            history_loaded: false,
            history_loading: false,
            history_loading_started: None,
            history_delay_task: None,
            pinned_loading_started: None,
            pinned_delay_task: None,
            history_task: None,
            clear_task: None,
        }
    }
}

pub(super) fn render_browser_privacy_section(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let bd = &view.browser_data;
    let all_time = bd.clear_range.allows_cookies_and_cache();
    let can_clear = !bd.clear_busy
        && (bd.clear_history
            || bd.clear_downloads
            || (all_time && (bd.clear_cookies || bd.clear_cache)));

    let mut card = linear_card(palette).child(setting_row(
        "Clear browsing data",
        "Remove browsing history by time range, or clear all cookies, sign-ins, and cached files.",
        palette,
        div()
            .debug_selector(|| "browser-open-clear-data".into())
            .child(action_button(
                "browser-open-clear-data",
                if bd.clear_modal_open {
                    "Close"
                } else {
                    "Clear browsing data…"
                },
                IconName::Delete,
                bd.clear_busy,
                palette,
                cx.listener(|this, _, _, cx| {
                    this.browser_data.clear_modal_open = !this.browser_data.clear_modal_open;
                    cx.notify();
                }),
            )),
    ));

    if bd.clear_modal_open {
        let mut range_pills = h_flex().flex_wrap().items_center().gap(px(4.0));
        for range in ClearTimeRange::ALL {
            let rid = range.id();
            range_pills = range_pills.child(
                div()
                    .debug_selector(move || format!("browser-clear-range-{rid}"))
                    .child(crate::popover::filter_chip(
                        SharedString::from(format!("browser-clear-range-{rid}")),
                        range.label(),
                        bd.clear_range == range,
                        !bd.clear_busy,
                        &palette,
                        cx.listener(move |this, _, _, cx| {
                            this.browser_data.clear_range = range;
                            cx.notify();
                        }),
                    )),
            );
        }
        let well_bg = if palette.is_dark {
            palette.card
        } else {
            palette.window
        };
        let modal = v_flex()
            .debug_selector(|| "browser-clear-data-modal".into())
            .p(px(12.0))
            .gap(px(10.0))
            .rounded(px(8.0))
            .bg(well_bg)
            .border_1()
            .border_color(palette.hairline_strong)
            .child(
                v_flex()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_medium()
                            .text_color(palette.text_secondary)
                            .child("Time range"),
                    )
                    .child(range_pills),
            )
            .child(
                v_flex()
                    .gap(px(6.0))
                    .child(data_type_checkbox(
                        "browser-clear-chk-history",
                        "Browsing history",
                        "Visited page URLs and titles in Sage history.",
                        bd.clear_history,
                        true,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.browser_data.clear_history = !this.browser_data.clear_history;
                            cx.notify();
                        }),
                    ))
                    .child(data_type_checkbox(
                        "browser-clear-chk-cookies",
                        "Cookies and site data",
                        if all_time {
                            "Signs you out of sites and clears cookies, cache, and storage for visited origins."
                        } else {
                            "Only available when Time range is set to All time (Chromium CDP cookies carry no timestamp)."
                        },
                        all_time && bd.clear_cookies,
                        all_time,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.browser_data.clear_cookies = !this.browser_data.clear_cookies;
                            cx.notify();
                        }),
                    ))
                    .child(data_type_checkbox(
                        "browser-clear-chk-cache",
                        "Cached images and files",
                        if all_time {
                            "Frees cached assets stored by the in-app browser."
                        } else {
                            "Only available when Time range is set to All time."
                        },
                        all_time && bd.clear_cache,
                        all_time,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.browser_data.clear_cache = !this.browser_data.clear_cache;
                            cx.notify();
                        }),
                    ))
                    .child(data_type_checkbox(
                        "browser-clear-chk-downloads",
                        "Download list",
                        "Clears completed and canceled entries from the Downloads popover (keeps files on disk).",
                        bd.clear_downloads,
                        true,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.browser_data.clear_downloads = !this.browser_data.clear_downloads;
                            cx.notify();
                        }),
                    )),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(action_button(
                        "browser-cancel-clear-data",
                        "Cancel",
                        IconName::Close,
                        bd.clear_busy,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.browser_data.clear_modal_open = false;
                            cx.notify();
                        }),
                    ))
                    .child(
                        div()
                            .id("browser-confirm-clear-data")
                            .debug_selector(|| "browser-confirm-clear-data".into())
                            .px(px(12.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(if can_clear {
                                palette.danger_surface
                            } else {
                                palette.card
                            })
                            .border_1()
                            .border_color(if can_clear {
                                palette.danger
                            } else {
                                palette.hairline
                            })
                            .text_size(px(12.0))
                            .font_medium()
                            .text_color(if can_clear {
                                palette.danger
                            } else {
                                palette.text_disabled
                            })
                            .when(can_clear, |el| {
                                el.cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.run_clear_browsing_data(cx);
                                    }))
                            })
                            .child(if bd.clear_busy {
                                "Clearing…"
                            } else {
                                "Clear data"
                            }),
                    ),
            );
        card = card.child(divider(palette)).child(card_row().child(modal));
    }

    card_section(
        "Privacy & Site Data",
        Some("Manage cookies, cached files, and browsing history for the in-app browser."),
        card,
        palette,
    )
    .into_any_element()
}

fn data_type_checkbox(
    id: &'static str,
    title: &'static str,
    subtitle: &'static str,
    checked: bool,
    enabled: bool,
    palette: SagePalette,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let box_bg = if !enabled {
        palette.card
    } else if checked {
        palette.accent_surface
    } else {
        palette.composer
    };
    let box_border = if !enabled {
        palette.hairline
    } else if checked {
        palette.accent
    } else {
        palette.hairline_strong
    };
    h_flex()
        .id(id)
        .debug_selector(move || format!("{id}:{}", if enabled { "enabled" } else { "disabled" }))
        .items_start()
        .gap(px(8.0))
        .py(px(2.0))
        .when(enabled, |el| el.cursor_pointer().on_click(on_click))
        .when(!enabled, |el| el.opacity(0.55))
        .child(
            div()
                .mt(px(2.0))
                .size(px(15.0))
                .rounded(px(4.0))
                .bg(box_bg)
                .border_1()
                .border_color(box_border)
                .flex()
                .items_center()
                .justify_center()
                .when(checked && enabled, |el| {
                    el.child(
                        Icon::new(IconName::Check)
                            .size(px(10.0))
                            .text_color(palette.accent_text),
                    )
                }),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_medium()
                        .text_color(palette.text_primary)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(palette.text_muted)
                        .child(subtitle),
                ),
        )
        .into_any_element()
}
