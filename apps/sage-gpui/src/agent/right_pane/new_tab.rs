//! New tab launcher (`F2`, `F5`): "Search files or enter a URL" box, "Open" equal-size tiles
//! with small top-left glyph and label below, Pinned Apps, and Active chats.

use std::time::Duration;

use gpui::{
    AnyElement, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Stateful, StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};

use crate::browser::BrowserPane;
use crate::state::{RightPaneLens, WorkbenchState};
use crate::theme::SagePalette;

use super::AgentRightPane;
use super::new_tab_lists::{render_new_tab_file_matches, render_pinned_apps};

const BROWSER_IDLE_SLEEP_SECS: u64 = 60;

fn looks_like_url(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() || s.contains(' ') {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("localhost:")
        || lower == "localhost"
        || lower.starts_with("127.0.0.1")
    {
        return true;
    }
    if s.contains('/') || s.contains('\\') {
        return false;
    }
    if let Some((_, tld)) = s.rsplit_once('.') {
        matches!(
            tld.to_ascii_lowercase().as_str(),
            "com" | "org" | "net" | "io" | "dev" | "app" | "ai" | "co" | "edu" | "gov" | "local"
        )
    } else {
        false
    }
}

impl AgentRightPane {
    pub(super) fn cancel_browser_idle_sleep(&mut self) {
        self.browser_idle_task = None;
    }

    pub(super) fn schedule_browser_idle_sleep(&mut self, cx: &mut Context<Self>) {
        if self.browser_idle_task.is_some() || self.browser.is_none() {
            return;
        }
        self.browser_idle_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(BROWSER_IDLE_SLEEP_SECS))
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.browser_idle_task = None;
                let s = pane.state.read(cx);
                let visible = s.window_mode == sage_domain::chat::WorkbenchWindowMode::Agent
                    && s.right_pane_open
                    && s.right_pane_lens == RightPaneLens::Preview;
                if !visible {
                    pane.browser = None;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn ensure_browser(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<BrowserPane> {
        self.cancel_browser_idle_sleep();
        if let Some(browser) = &self.browser {
            browser.update(cx, |b, cx| b.set_visible(true, cx));
            return browser.clone();
        }
        let state = self.state.clone();
        let browser = cx.new(|cx| BrowserPane::new(state, window, cx));
        self.browser = Some(browser.clone());
        browser
    }

    pub(super) fn on_new_tab_query_changed(&mut self, cx: &mut Context<Self>) {
        self.new_tab_search_idx = 0;
        if !self.new_tab_url_input.read(cx).value().trim().is_empty() {
            self.file_tree.sync_for_active_project(&self.state, cx);
            self.file_tree.ensure_flat_index(&self.state, cx);
        }
        cx.notify();
    }

    pub(super) fn submit_new_tab_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.new_tab_url_input.read(cx).value().trim().to_owned();
        if query.is_empty() {
            return;
        }
        if !looks_like_url(&query) {
            let lower = query.to_lowercase();
            let matches: Vec<_> = self
                .file_tree
                .flat_index
                .iter()
                .filter(|e| e.resource.relative_path.to_lowercase().contains(&lower))
                .take(8)
                .collect();
            let idx = self.new_tab_search_idx.min(matches.len().saturating_sub(1));
            if let Some(entry) = matches.get(idx) {
                let res = entry.resource.clone();
                self.new_tab_search_idx = 0;
                self.new_tab_url_input
                    .update(cx, |input, cx| input.set_value("", window, cx));
                self.state
                    .update(cx, |s, cx| s.peek_file_in_right_pane(res, cx));
                return;
            }
            return;
        }
        self.new_tab_search_idx = 0;
        self.new_tab_url_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.open_preview_url(query, window, cx);
    }

    pub(super) fn step_new_tab_search(&mut self, delta: isize, cx: &mut Context<Self>) {
        let query = self
            .new_tab_url_input
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        if query.is_empty() || looks_like_url(&query) {
            return;
        }
        let count = self
            .file_tree
            .flat_index
            .iter()
            .filter(|e| e.resource.relative_path.to_lowercase().contains(&query))
            .take(8)
            .count();
        if count == 0 {
            self.new_tab_search_idx = 0;
            return;
        }
        self.new_tab_search_idx =
            (self.new_tab_search_idx as isize + delta).rem_euclid(count as isize) as usize;
        cx.notify();
    }

    pub(super) fn open_preview_url(
        &mut self,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let browser = self.ensure_browser(window, cx);
        browser.update(cx, |pane, cx| pane.load_url(url, window, cx));
        self.state.update(cx, |s, cx| {
            s.open_right_pane_lens(RightPaneLens::Preview, cx);
        });
        cx.notify();
    }
}

pub(super) fn render_new_tab(
    pane: &AgentRightPane,
    _s: &WorkbenchState,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let query = pane
        .new_tab_url_input
        .read(cx)
        .value()
        .trim()
        .to_lowercase();
    let pinned_apps = &pane.pinned_apps_cache;

    let st_files = pane.state.clone();
    let ent_files = cx.entity();
    let st_term = pane.state.clone();
    let term_dock = pane.terminal_dock.clone();

    // Evenly laid out 5-tile flex-wrap grid (A16): 5 across when wide, 3+2 balanced when narrow.
    let tiles_grid = h_flex()
        .flex_wrap()
        .gap(px(10.0))
        .child(
            open_tile("rp-nt-term", IconName::SquareTerminal, "Terminal", p).on_click(
                move |_, _, cx| {
                    term_dock.update(cx, |d, cx| d.open_or_spawn_tab(true, cx));
                    st_term.update(cx, |s, cx| {
                        s.open_right_pane_lens(RightPaneLens::Terminal, cx);
                    });
                },
            ),
        )
        .child(
            open_tile("rp-nt-files", IconName::FolderOpen, "Files", p).on_click(move |_, _, cx| {
                ent_files.update(cx, |this, cx| {
                    this.file_tree.open = true;
                    let st = this.state.clone();
                    this.file_tree.sync_for_active_project(&st, cx);
                });
                st_files.update(cx, |s, cx| {
                    s.open_right_pane_lens(RightPaneLens::File, cx);
                });
            }),
        )
        .child(lens_tile(
            "rp-nt-changes",
            IconName::Replace,
            "Changes",
            RightPaneLens::Changes,
            &pane.state,
            p,
        ))
        .child(lens_tile(
            "rp-nt-browser",
            IconName::Globe,
            "Browser",
            RightPaneLens::Preview,
            &pane.state,
            p,
        ))
        .child(lens_tile(
            "rp-nt-art",
            IconName::LayoutDashboard,
            "Artifacts",
            RightPaneLens::Artifacts,
            &pane.state,
            p,
        ));

    let search_hits = (!query.is_empty() && !looks_like_url(&query))
        .then(|| render_new_tab_file_matches(pane, &query, p, cx));
    let pinned_section = render_pinned_apps(pinned_apps, p, cx);
    let ent_keys = cx.entity();

    v_flex()
        .id("rp-newtab-scroll")
        .flex_1()
        .min_h_0()
        .px(px(24.0))
        .py(px(28.0))
        .gap(px(22.0))
        .overflow_y_scrollbar()
        .child(
            v_flex()
                .w_full()
                .max_w(px(580.0))
                .mx_auto()
                .gap(px(8.0))
                .on_key_down(move |ev: &gpui::KeyDownEvent, _, cx| {
                    if ev.keystroke.key.eq_ignore_ascii_case("down") {
                        ent_keys.update(cx, |this, cx| this.step_new_tab_search(1, cx));
                        cx.stop_propagation();
                    } else if ev.keystroke.key.eq_ignore_ascii_case("up") {
                        ent_keys.update(cx, |this, cx| this.step_new_tab_search(-1, cx));
                        cx.stop_propagation();
                    }
                })
                .child(
                    h_flex()
                        .h(px(40.0))
                        .px(px(14.0))
                        .gap(px(8.0))
                        .rounded(px(999.0))
                        .bg(p.composer)
                        .border_1()
                        .border_color(p.hairline_strong)
                        .items_center()
                        .child(
                            Icon::new(IconName::Search)
                                .size(px(14.0))
                                .flex_shrink_0()
                                .text_color(p.text_muted),
                        )
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(&pane.new_tab_url_input)
                                    .small()
                                    .appearance(false)
                                    .bordered(false)
                                    .text_size(px(13.0))
                                    .p_0(),
                            ),
                        ),
                )
                .when_some(search_hits, |d, hits| d.child(hits)),
        )
        .child(
            v_flex()
                .w_full()
                .max_w(px(580.0))
                .mx_auto()
                .gap(px(10.0))
                .child(section_label("Open", p))
                .child(tiles_grid),
        )
        .when(!pinned_apps.is_empty(), |d| {
            d.child(
                v_flex()
                    .w_full()
                    .max_w(px(580.0))
                    .mx_auto()
                    .gap(px(6.0))
                    .child(section_label("Pinned Apps", p))
                    .child(pinned_section),
            )
        })
        .into_any_element()
}

fn lens_tile(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    lens: RightPaneLens,
    state: &Entity<WorkbenchState>,
    p: &SagePalette,
) -> Stateful<Div> {
    let st = state.clone();
    open_tile(id, icon, label, p).on_click(move |_, _, cx| {
        st.update(cx, |s, cx| {
            s.open_right_pane_lens(lens, cx);
        });
    })
}

fn open_tile(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    p: &SagePalette,
) -> Stateful<Div> {
    v_flex()
        .id(id)
        .flex_1()
        .min_w(px(104.0))
        .h(px(82.0))
        .p(px(14.0))
        .justify_between()
        .rounded(px(12.0))
        .bg(p.subcard)
        .border_1()
        .border_color(p.hairline)
        .cursor_pointer()
        .hover(|h| h.bg(p.row_hover))
        .child(Icon::new(icon).size(px(16.0)).text_color(p.text_secondary))
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_primary)
                .truncate()
                .child(label),
        )
}

fn section_label(label: &'static str, p: &SagePalette) -> impl IntoElement {
    div()
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.text_secondary)
        .child(label)
}
