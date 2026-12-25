//! Settings > Browser Privacy ("Clear browsing data…") modal and state (`BP-7`).
//!
//! Keeps cookies & cache checkboxes disabled with an explicit explanation whenever
//! a non-All-time range is selected (`BROWSER-PARITY-SPEC.md` d3/e11).

use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Role, SharedString, StatefulInteractiveElement, Styled, Task, Toggled, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex, input::InputState, v_flex};
use sage_workbench_store::Visit;

use super::SettingsView;
use super::ui::{action_button, card_row, card_section, divider, linear_card, setting_row};
use crate::browser::ClearTimeRange;
use crate::theme::SagePalette;
use crate::ui::KeyboardStop as _;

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
    pub history_groups: Vec<super::browser_history_group::HistoryGroup>,
    pub history_loaded: bool,
    pub history_loading: bool,
    pub history_delay: crate::loading::DelayedLoadTracker,
    pub pinned_delay: crate::loading::DelayedLoadTracker,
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
            history_groups: Vec::new(),
            history_loaded: false,
            history_loading: false,
            history_delay: crate::loading::DelayedLoadTracker::default(),
            pinned_delay: crate::loading::DelayedLoadTracker::default(),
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
        let (btn_bg, btn_border, btn_fg) = if can_clear {
            (palette.danger_surface, palette.danger, palette.danger)
        } else {
            (palette.card, palette.hairline, palette.text_disabled)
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
            .child(v_flex().gap(px(6.0)).children(
                [
                    (
                        "browser-clear-chk-history",
                        "Browsing history",
                        "Visited page URLs and titles in Sage history.",
                        bd.clear_history,
                        true,
                        (|d: &mut BrowserDataState| d.clear_history = !d.clear_history)
                            as fn(&mut BrowserDataState),
                    ),
                    (
                        "browser-clear-chk-cookies",
                        "Cookies and site data",
                        if all_time {
                            "Signs you out of all sites. Clears all cookies, and the stored data of the sites in your history."
                        } else {
                            "Only available when Time range is set to All time (Chromium CDP cookies carry no timestamp)."
                        },
                        all_time && bd.clear_cookies,
                        all_time,
                        |d| d.clear_cookies = !d.clear_cookies,
                    ),
                    (
                        "browser-clear-chk-cache",
                        "Cached images and files",
                        if all_time {
                            "Frees cached assets stored by the in-app browser."
                        } else {
                            "Only available when Time range is set to All time."
                        },
                        all_time && bd.clear_cache,
                        all_time,
                        |d| d.clear_cache = !d.clear_cache,
                    ),
                    (
                        "browser-clear-chk-downloads",
                        "Download list",
                        "Clears completed and canceled entries from the Downloads popover (keeps files on disk).",
                        bd.clear_downloads,
                        true,
                        |d| d.clear_downloads = !d.clear_downloads,
                    ),
                ]
                .into_iter()
                .map(|(id, title, sub, checked, enabled, toggle)| {
                    data_type_checkbox(
                        id,
                        title,
                        sub,
                        checked,
                        enabled,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            toggle(&mut this.browser_data);
                            cx.notify();
                        }),
                    )
                }),
            ))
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
                            .bg(btn_bg)
                            .border_1()
                            .border_color(btn_border)
                            .text_size(px(12.0))
                            .font_medium()
                            .text_color(btn_fg)
                            .when(can_clear, |el| {
                                el.cursor_pointer()
                                    .button_stop("Clear data", &palette)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.run_clear_browsing_data(cx);
                                    }))
                            })
                            .child(if bd.clear_busy { "Clearing…" } else { "Clear data" }),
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
    let (box_bg, box_border) = if !enabled {
        (palette.card, palette.hairline)
    } else if checked {
        (palette.accent_surface, palette.accent)
    } else {
        (palette.composer, palette.hairline_strong)
    };
    h_flex()
        .id(id)
        .debug_selector(move || format!("{id}:{}", if enabled { "enabled" } else { "disabled" }))
        .items_start()
        .gap(px(8.0))
        .py(px(2.0))
        .role(Role::CheckBox)
        .aria_label(title)
        .aria_toggled(Toggled::from(checked))
        .when(enabled, |el| {
            el.cursor_pointer()
                .keyboard_stop(&palette)
                .on_click(on_click)
        })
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
