//! Settings > Browser Browsing History card and off-UI-thread clear/delete actions (`BP-7`).

use std::collections::HashSet;

use gpui::{
    Context, Div, InteractiveElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{IconName, StyledExt as _, h_flex, v_flex};
use sage_domain::chat::WorkbenchWindowMode;

use super::SettingsView;
use super::browser_history_group::{
    HistoryGroup, day_section_label, group_same_day_visits, local_ymd_hm,
};
use super::rows::{count_badge, muted_text, note_row, row_title};
use super::ui::{card_row, icon_action_button, search_box};
use sage_gpui_core::browser::{ClearBrowsingDataRequest, clear_browsing_data, render_site_favicon};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{KeyboardStop as _, toast, words};

const HISTORY_PAGE_LIMIT: u32 = 50;

pub(super) fn render_browser_history_inline(
    view: &SettingsView,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> Div {
    let bd = &view.browser_data;
    let mut rows = vec![
        card_row()
            .gap(px(8.0))
            .child(
                h_flex()
                    .justify_between()
                    .gap(px(8.0))
                    .child(row_title("Browsing history", palette))
                    .child(count_badge(
                        format!("{} shown", bd.history_groups.len()),
                        palette,
                    )),
            )
            .child(
                h_flex()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .debug_selector(|| "browser-history-search".into())
                            .child(search_box(&bd.history_search_input, palette)),
                    )
                    .child(icon_action_button(
                        "browser-history-refresh",
                        IconName::RefreshCw,
                        "Refresh browsing history",
                        bd.history_loading,
                        palette,
                        cx.listener(|this, _, _, cx| this.refresh_browser_history(cx)),
                    )),
            ),
    ];

    if bd.history_loading && bd.history_rows.is_empty() {
        if bd.history_delay.phase() != sage_gpui_core::loading::DelayedPhase::Hidden {
            rows.push(super::browser_ops::two_line_skeleton_row(
                "settings-history-sk",
                240.0,
                180.0,
                &palette,
                view.was_visible,
            ));
        }
    } else if bd.history_rows.is_empty() {
        let query = bd.history_search_input.read(cx).value();
        let note = if query.trim().is_empty() {
            "No browsing history yet."
        } else {
            "No matching browsing history."
        };
        rows.push(note_row(note, palette));
    } else {
        let now_ms = sage_core::time::now_millis();
        let today = local_ymd_hm(now_ms).0;
        let yesterday = local_ymd_hm(now_ms - 86_400_000).0;
        let mut last_day = None;
        for group in &bd.history_groups {
            if last_day.replace(group.day) != Some(group.day) {
                let day = day_section_label(group.day, today, yesterday);
                rows.push(
                    muted_text(px(11.0), day, palette)
                        .px(px(14.0))
                        .py(px(6.0))
                        .bg(palette.subcard)
                        .font_semibold(),
                );
            }
            rows.push(render_visit_row(group, palette, mono, cx));
        }
    }

    rows.into_iter()
        .enumerate()
        .fold(v_flex().w_full().min_w_0(), |col, (idx, row)| {
            col.when(idx > 0, |c| c.child(super::ui::divider(palette)))
                .child(row)
        })
}

fn render_visit_row(
    group: &HistoryGroup,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> Div {
    let first_id = group.ids[0];
    let (visit_ids, opened_url) = (group.ids.clone(), group.url.clone());
    let count = (group.ids.len() > 1).then(|| {
        words(10.5, palette.text_muted, format!("×{}", group.ids.len()))
            .flex_shrink_0()
            .px(px(5.0))
            .py(px(1.0))
            .rounded(px(4.0))
            .bg(palette.row_selected)
    });
    let title = row_title(group.title.clone(), palette)
        .min_w_0()
        .text_size(ui_px(12.5))
        .truncate();
    let small =
        |text: &str| muted_text(px(11.0), text.to_owned(), palette).font_family(mono.clone());
    let page = h_flex()
        .id(SharedString::from(format!("browser-hist-open-{first_id}")))
        .debug_selector(move || format!("browser-history-row-{first_id}"))
        .flex_1()
        .min_w_0()
        .gap(px(8.0))
        .px(px(4.0))
        .py(px(2.0))
        .rounded(px(5.0))
        .cursor_pointer()
        .hover(move |row| row.bg(palette.row_hover))
        .button_stop(group.title.clone(), &palette)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.open_history_url_in_browser(opened_url.clone(), cx);
        }))
        .child(render_site_favicon(
            Some(&group.url),
            15.0,
            palette.text_muted,
        ))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(h_flex().gap(px(6.0)).child(title).children(count))
                .child(small(&group.url).truncate()),
        );
    let remove = icon_action_button(
        format!("browser-history-remove-{first_id}"),
        IconName::Close,
        "Remove from history",
        false,
        palette,
        cx.listener(move |this, _, _, cx| {
            this.remove_browser_history_entries(visit_ids.clone(), cx);
        }),
    );
    card_row().child(
        h_flex()
            .gap(px(8.0))
            .child(page)
            .child(small(&group.time_label).flex_shrink_0())
            .child(remove),
    )
}

impl SettingsView {
    pub(super) fn refresh_browser_history(&mut self, cx: &mut Context<Self>) {
        let query = self
            .browser_data
            .history_search_input
            .read(cx)
            .value()
            .to_string();
        let svg = cx.svg_renderer();
        self.browser_data.history_loading = true;
        self.browser_data
            .history_delay
            .start(cx, |view| &mut view.browser_data.history_delay);
        self.browser_data.history_task = self.in_background(
            cx,
            move |runtime| {
                let history = runtime.browsing_history();
                sage_gpui_core::browser::hydrate_favicons_from_history(&history, &svg);
                history.page(query, None, HISTORY_PAGE_LIMIT)
            },
            |this, page, cx| {
                sage_gpui_core::browser::flush_dropped_favicons(cx);
                this.browser_data.history_loading = false;
                this.browser_data.history_delay.reset();
                match page {
                    Ok(page) => {
                        this.browser_data.history_groups = group_same_day_visits(&page.visits);
                        this.browser_data.history_rows = page.visits;
                    }
                    Err(err) => {
                        let msg = format!("Could not load history: {err}");
                        toast(&this.state, msg, true, cx);
                    }
                }
            },
        );
    }

    pub(super) fn remove_browser_history_entries(
        &mut self,
        visit_ids: Vec<i64>,
        cx: &mut Context<Self>,
    ) {
        let drop_set: HashSet<i64> = visit_ids.iter().copied().collect();
        self.browser_data
            .history_rows
            .retain(|v| !drop_set.contains(&v.id));
        self.browser_data.history_groups = group_same_day_visits(&self.browser_data.history_rows);
        let removal = self.in_background(
            cx,
            move |runtime| runtime.browsing_history().remove(visit_ids),
            |this, removed, cx| {
                if let Err(err) = removed {
                    let msg = format!("Could not delete history item: {err}");
                    toast(&this.state, msg, true, cx);
                    this.refresh_browser_history(cx);
                }
            },
        );
        if let Some(removal) = removal {
            removal.detach();
        }
    }

    pub(super) fn open_history_url_in_browser(&mut self, url: String, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.set_window_mode(WorkbenchWindowMode::Agent, cx);
            s.open_or_focus_browser_url(url, cx);
        });
    }

    pub(super) fn run_clear_browsing_data(&mut self, cx: &mut Context<Self>) {
        if self.browser_data.clear_busy {
            return;
        }
        let req = ClearBrowsingDataRequest {
            range: self.browser_data.clear_range,
            clear_history: self.browser_data.clear_history,
            clear_cookies: self.browser_data.clear_cookies,
            clear_cache: self.browser_data.clear_cache,
        };
        let clear_downloads = self.browser_data.clear_downloads;
        self.browser_data.clear_busy = true;
        let toast_id = self.state.update(cx, |s, cx| {
            s.push_progress_toast("Clearing browsing data…", cx)
        });
        self.browser_data.clear_task = self.in_background(
            cx,
            move |runtime| {
                let profile = runtime.browser_profile_dir();
                clear_browsing_data(&req, &runtime.browsing_history(), &profile)
            },
            move |this, res, cx| {
                sage_gpui_core::browser::flush_dropped_favicons(cx);
                this.browser_data.clear_busy = false;
                let (msg, is_err) = match res {
                    Ok(report) => {
                        this.browser_data.clear_modal_open = false;
                        let mut parts = Vec::new();
                        if req.clear_history {
                            parts.push(format!("{} history entries", report.history_removed));
                        }
                        if report.cookies_cleared {
                            parts.push(
                                "all cookies, stored data of the sites in your history".to_owned(),
                            );
                        }
                        if report.cache_cleared {
                            parts.push("cache".to_owned());
                        }
                        if clear_downloads {
                            let dl = sage_gpui_core::browser::clear_finished_downloads();
                            parts.push(format!("{dl} downloads"));
                        }
                        if req.clear_history {
                            this.refresh_browser_history(cx);
                        }
                        let msg = if parts.is_empty() {
                            "Browsing data cleared.".to_owned()
                        } else {
                            format!("Cleared {}.", parts.join(", "))
                        };
                        (msg, false)
                    }
                    Err(err) => (format!("Could not clear data: {err}"), true),
                };
                this.state.update(cx, |s, cx| {
                    s.finish_progress_toast(toast_id, msg, is_err, cx)
                });
            },
        );
    }
}
