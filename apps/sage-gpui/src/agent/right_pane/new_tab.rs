//! New tab launcher (`R07`): live URL bar, Tools grid, real Pinned Apps, and Active chats.

use std::time::Duration;

use gpui::{
    AnyElement, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Stateful, StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};

use crate::browser::BrowserPane;
use crate::state::{ActiveOverlay, EditorTabKind, RightPaneLens, WorkbenchState};
use crate::theme::SagePalette;

use super::AgentRightPane;
use super::changes::{collect_changes, total_stats};
use super::new_tab_lists::{render_active_chats, render_pinned_apps};

const BROWSER_IDLE_SLEEP_SECS: u64 = 60;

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

    pub(super) fn submit_new_tab_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.new_tab_url_input.read(cx).value().trim().to_owned();
        if url.is_empty() {
            return;
        }
        self.new_tab_url_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.open_preview_url(url, window, cx);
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
    s: &WorkbenchState,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let changes = collect_changes(s, pane.scope);
    let (adds, dels) = total_stats(&changes);
    let art_count = pane.resolved_artifacts_count(s);
    let first_res = changes.first().map(|c| c.resource.clone());
    let pinned_apps = &pane.pinned_apps_cache;

    let browser_sub = if pinned_apps.is_empty() {
        "Open preview".to_owned()
    } else {
        format!("{} pinned", pinned_apps.len())
    };
    let art_sub = match art_count {
        0 => "No artifacts yet".to_owned(),
        1 => "1 item".to_owned(),
        n => format!("{n} items"),
    };

    let st_files = pane.state.clone();
    let st_term = pane.state.clone();
    let term_dock = pane.terminal_dock.clone();
    let open_files_count = s
        .editor_tabs
        .iter()
        .filter(|t| matches!(t.kind, EditorTabKind::File { .. }))
        .count();
    let row1 = h_flex()
        .gap(px(8.0))
        .child(lens_tile(
            "rp-nt-changes",
            IconName::Replace,
            ("Changes", format!("+{adds} −{dels}")),
            RightPaneLens::Changes,
            &pane.state,
            p,
        ))
        .child(
            tool_tile(
                "rp-nt-files",
                IconName::File,
                "Files",
                format!("{open_files_count} open"),
                p,
            )
            .on_click(move |_, _, cx| {
                let fallback = first_res.clone();
                st_files.update(cx, |s, cx| {
                    if s.right_pane_file.is_some() {
                        s.open_right_pane_lens(RightPaneLens::File, cx);
                    } else if let Some(r) = fallback {
                        s.peek_file_in_right_pane(r, cx);
                    } else {
                        s.overlay = Some(ActiveOverlay::QuickOpen);
                        cx.notify();
                    }
                });
            }),
        )
        .child(
            tool_tile(
                "rp-nt-term",
                IconName::SquareTerminal,
                "Terminal",
                "Ctrl+J".to_owned(),
                p,
            )
            .on_click(move |_, _, cx| {
                term_dock.update(cx, |d, cx| d.open_or_spawn_tab(true, cx));
                st_term.update(cx, |s, cx| {
                    s.open_right_pane_lens(RightPaneLens::Terminal, cx);
                });
            }),
        );

    let row2 = h_flex()
        .gap(px(8.0))
        .child(lens_tile(
            "rp-nt-art",
            IconName::LayoutDashboard,
            ("Artifacts", art_sub),
            RightPaneLens::Artifacts,
            &pane.state,
            p,
        ))
        .child(lens_tile(
            "rp-nt-browser",
            IconName::Globe,
            ("Browser tab", browser_sub),
            RightPaneLens::Preview,
            &pane.state,
            p,
        ))
        .child(div().flex_1().min_w_0());

    let pinned_section = render_pinned_apps(pinned_apps, p, cx);
    let chats = render_active_chats(pane, s, p);

    v_flex()
        .id("rp-newtab-scroll")
        .flex_1()
        .min_h_0()
        .p(px(22.0))
        .gap(px(20.0))
        .overflow_y_scrollbar()
        .child(
            h_flex()
                .h(px(36.0))
                .px(px(10.0))
                .gap(px(8.0))
                .rounded(px(8.0))
                .bg(p.composer)
                .border_1()
                .border_color(p.hairline_strong)
                .items_center()
                .child(
                    Icon::new(IconName::Globe)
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
        .child(
            v_flex()
                .gap(px(8.0))
                .child(section_label("Tools", p))
                .child(row1)
                .child(row2),
        )
        .child(
            v_flex()
                .gap(px(6.0))
                .child(section_label("Pinned Apps", p))
                .child(pinned_section),
        )
        .when_some(chats, |d, list| {
            d.child(
                v_flex()
                    .gap(px(6.0))
                    .child(section_label("Active chats", p))
                    .child(list),
            )
        })
        .into_any_element()
}

fn lens_tile(
    id: &'static str,
    icon: IconName,
    (label, sub): (&'static str, String),
    lens: RightPaneLens,
    state: &Entity<WorkbenchState>,
    p: &SagePalette,
) -> Stateful<Div> {
    let st = state.clone();
    tool_tile(id, icon, label, sub, p).on_click(move |_, _, cx| {
        st.update(cx, |s, cx| {
            s.open_right_pane_lens(lens, cx);
        });
    })
}

fn tool_tile(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    sub: String,
    p: &SagePalette,
) -> Stateful<Div> {
    v_flex()
        .id(id)
        .flex_1()
        .min_w_0()
        .h(px(84.0))
        .px(px(12.0))
        .gap(px(4.0))
        .justify_center()
        .rounded(px(10.0))
        .bg(p.subcard)
        .border_1()
        .border_color(p.hairline)
        .cursor_pointer()
        .hover(|h| h.bg(p.row_hover))
        .child(Icon::new(icon).size(px(18.0)).text_color(p.text_body))
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_body)
                .child(label),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(p.text_muted)
                .truncate()
                .child(sub),
        )
}

fn section_label(label: &'static str, p: &SagePalette) -> impl IntoElement {
    div()
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_muted)
        .child(label)
}
