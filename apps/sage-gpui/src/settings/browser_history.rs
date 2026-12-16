//! Settings > Browser Browsing History card and off-UI-thread clear/delete actions (`BP-7`).

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::{IconName, Sizable as _, StyledExt as _, h_flex, input::Input, v_flex};
use sage_domain::chat::WorkbenchWindowMode;

use super::SettingsView;
use super::ui::{
    card_row, divider, icon_action_button, linear_card, status_badge, subsection_header_with_right,
};
use crate::browser::{ClearBrowsingDataRequest, clear_browsing_data};
use crate::theme::SagePalette;

const HISTORY_PAGE_LIMIT: u32 = 25;

pub(super) fn render_browser_history_section(
    view: &SettingsView,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let bd = &view.browser_data;
    let mut card = linear_card(palette).child(
        card_row().child(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .debug_selector(|| "browser-history-search".into())
                        .child(Input::new(&bd.history_search_input).small()),
                )
                .child(icon_action_button(
                    "browser-history-refresh",
                    IconName::RefreshCw,
                    bd.history_loading,
                    palette,
                    cx.listener(|this, _, _, cx| this.refresh_browser_history(cx)),
                )),
        ),
    );

    if bd.history_loading && bd.history_rows.is_empty() {
        let show_skeleton = bd.history_loading_started.is_some_and(|t| {
            crate::loading::DelayedStatus::phase(t.elapsed())
                != crate::loading::DelayedPhase::Hidden
        });
        if show_skeleton {
            card = card.child(divider(palette)).child(
                card_row().child(
                    v_flex()
                        .gap(px(8.0))
                        .child(crate::loading::render_skeleton(
                            "settings-history-sk-1",
                            px(240.0),
                            px(14.0),
                            px(4.0),
                            &palette,
                            view.was_visible,
                        ))
                        .child(crate::loading::render_skeleton(
                            "settings-history-sk-2",
                            px(180.0),
                            px(12.0),
                            px(4.0),
                            &palette,
                            view.was_visible,
                        )),
                ),
            );
        }
    } else if bd.history_rows.is_empty() {
        card = card.child(divider(palette)).child(
            card_row().child(
                div()
                    .text_size(px(12.5))
                    .text_color(palette.text_muted)
                    .child("No matching browsing history."),
            ),
        );
    } else {
        for visit in &bd.history_rows {
            let visit_id = visit.id;
            let open_url = visit.url.clone();
            let title = visit
                .title
                .as_deref()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or(&visit.url)
                .to_owned();
            let hover_bg = palette.row_hover;
            card = card.child(divider(palette)).child(
                card_row().child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .id(SharedString::from(format!("browser-hist-open-{visit_id}")))
                                .debug_selector(move || format!("browser-history-row-{visit_id}"))
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(px(8.0))
                                .px(px(4.0))
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_history_url_in_browser(open_url.clone(), cx);
                                }))
                                .child(crate::browser::render_site_favicon(
                                    Some(&visit.url),
                                    15.0,
                                    palette.text_muted,
                                ))
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_medium()
                                                .text_color(palette.text_primary)
                                                .truncate()
                                                .child(title),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .font_family(mono.clone())
                                                .text_color(palette.text_muted)
                                                .truncate()
                                                .child(visit.url.clone()),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .debug_selector(move || {
                                    format!("browser-history-remove-{visit_id}")
                                })
                                .child(icon_action_button(
                                    format!("browser-history-remove-{visit_id}"),
                                    IconName::Close,
                                    false,
                                    palette,
                                    cx.listener(move |this, _, _, cx| {
                                        this.remove_browser_history_entry(visit_id, cx);
                                    }),
                                )),
                        ),
                ),
            );
        }
    }

    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(10.0))
        .child(subsection_header_with_right(
            "Browsing History",
            Some("Search, reopen, or remove visited pages from Sage's in-app browser.".into()),
            status_badge(
                format!("{} shown", bd.history_rows.len()),
                palette.row_selected,
                palette.text_secondary,
            ),
            palette,
        ))
        .child(card)
        .into_any_element()
}

impl SettingsView {
    pub(super) fn refresh_browser_history(&mut self, cx: &mut Context<Self>) {
        let query = self
            .browser_data
            .history_search_input
            .read(cx)
            .value()
            .to_string();
        let history = self.state.read(cx).runtime.browsing_history();
        let svg = cx.svg_renderer();
        self.browser_data.history_loading = true;
        self.browser_data.history_loading_started = Some(std::time::Instant::now());
        self.browser_data.history_delay_task =
            Some(crate::loading::schedule_delayed_repaint(cx, |view| {
                view.browser_data.history_loading
            }));
        cx.notify();
        self.browser_data.history_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    crate::browser::hydrate_favicons_from_history(&history, &svg);
                    history
                        .page(query, None, HISTORY_PAGE_LIMIT)
                        .map(|p| p.visits)
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                crate::browser::flush_dropped_favicons(cx);
                this.browser_data.history_loading = false;
                this.browser_data.history_loading_started = None;
                this.browser_data.history_delay_task = None;
                this.browser_data.history_loaded = true;
                this.browser_data.history_task = None;
                match res {
                    Ok(rows) => this.browser_data.history_rows = rows,
                    Err(err) => {
                        this.push_pw_toast(format!("Failed to load history: {err}"), true, cx)
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn remove_browser_history_entry(&mut self, visit_id: i64, cx: &mut Context<Self>) {
        let history = self.state.read(cx).runtime.browsing_history();
        self.browser_data.history_rows.retain(|v| v.id != visit_id);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { history.remove(vec![visit_id]).map_err(|e| e.to_string()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Err(err) = res {
                    this.push_pw_toast(format!("Failed to delete history item: {err}"), true, cx);
                    this.refresh_browser_history(cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn open_history_url_in_browser(&mut self, url: String, cx: &mut Context<Self>) {
        self.close_settings_view(cx);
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
        let rt = self.state.read(cx).runtime.clone();
        self.browser_data.clear_busy = true;
        let toast_id = self.state.update(cx, |s, cx| {
            s.push_progress_toast("Clearing browsing data…", cx)
        });
        cx.notify();
        self.browser_data.clear_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let history = rt.browsing_history();
                    let profile = rt.browser_profile_dir();
                    clear_browsing_data(&req, &history, &profile)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                crate::browser::flush_dropped_favicons(cx);
                this.browser_data.clear_busy = false;
                this.browser_data.clear_task = None;
                match res {
                    Ok(report) => {
                        this.browser_data.clear_modal_open = false;
                        let mut parts = Vec::new();
                        if req.clear_history {
                            parts.push(format!("{} history entries", report.history_removed));
                        }
                        if report.cookies_cleared {
                            parts.push("cookies & site data".to_owned());
                        }
                        if report.cache_cleared {
                            parts.push("cache".to_owned());
                        }
                        if clear_downloads {
                            let dl = crate::browser::clear_finished_downloads();
                            parts.push(format!("{dl} downloads"));
                        }
                        let msg = if parts.is_empty() {
                            "Browsing data cleared.".to_owned()
                        } else {
                            format!("Cleared {}.", parts.join(", "))
                        };
                        this.state.update(cx, |s, cx| {
                            s.finish_progress_toast(toast_id, msg, false, cx)
                        });
                        if req.clear_history {
                            this.refresh_browser_history(cx);
                        }
                    }
                    Err(err) => {
                        this.state.update(cx, |s, cx| {
                            s.finish_progress_toast(
                                toast_id,
                                format!("Failed to clear data: {err}"),
                                true,
                                cx,
                            );
                        });
                    }
                }
                cx.notify();
            });
        }));
    }
}
