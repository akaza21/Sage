//! New tab launcher (`F2`, `F5`): "Search files or enter a URL" box, "Open" equal-size tiles
//! with small top-left glyph and label below, Pinned Apps, and Active chats.

use gpui::{
    AnyElement, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};

use crate::browser::looks_like_url;
use crate::state::{RightPaneLens, WorkbenchState};
use crate::theme::SagePalette;

use super::AgentRightPane;
use super::new_tab_lists::{render_new_tab_file_matches, render_pinned_apps};

impl AgentRightPane {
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
                    .update(cx, |s, cx| s.open_file_in_editor(res, cx));
                return;
            }
            return;
        }
        self.new_tab_search_idx = 0;
        self.new_tab_url_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.open_browser_url(query, window, cx);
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
    let st_browser = pane.state.clone();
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
                    let st = this.state.clone();
                    this.file_tree.sync_for_active_project(&st, cx);
                });
                st_files.update(cx, |s, cx| {
                    s.open_right_pane_lens(RightPaneLens::Files, cx);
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
        .child(
            open_tile("rp-nt-browser", IconName::Globe, "Browser", p)
                .debug_selector(|| "rp-nt-browser".into())
                .on_click(move |_, _, cx| {
                    st_browser.update(cx, |s, cx| {
                        s.open_new_browser_tab(None, cx);
                    });
                }),
        )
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

    let st_ctrl_t = pane.state.clone();
    v_flex()
        .id("rp-newtab-scroll")
        .key_context(crate::browser::keys::BROWSER_TAB_KEY_CONTEXT)
        .on_action(move |_: &crate::browser::keys::BrowserNewTab, _, cx| {
            st_ctrl_t.update(cx, |s, cx| {
                s.open_new_browser_tab(None, cx);
            });
        })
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
        .when(!pane.detected_dev_ports.is_empty(), |d| {
            let ports = pane.detected_dev_ports.clone();
            let ent = cx.entity();
            d.child(
                v_flex()
                    .w_full()
                    .max_w(px(580.0))
                    .mx_auto()
                    .gap(px(6.0))
                    .child(section_label("Running local servers", p))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap(px(6.0))
                            .children(ports.into_iter().map(move |port| {
                                let target = format!("http://localhost:{port}");
                                let ent = ent.clone();
                                h_flex()
                                    .id(SharedString::from(format!("rp-nt-dev-{port}")))
                                    .h(px(28.0))
                                    .px(px(10.0))
                                    .gap(px(6.0))
                                    .rounded(px(7.0))
                                    .bg(p.subcard)
                                    .border_1()
                                    .border_color(p.hairline)
                                    .items_center()
                                    .cursor_pointer()
                                    .hover(|h| h.bg(p.row_hover))
                                    .on_click(move |_, window, cx| {
                                        let url = target.clone();
                                        ent.update(cx, |pane, cx| {
                                            pane.open_browser_url(url, window, cx)
                                        });
                                    })
                                    .child(
                                        Icon::new(IconName::Globe)
                                            .size(px(12.0))
                                            .text_color(p.accent),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(p.text_primary)
                                            .child(format!("localhost:{port}")),
                                    )
                            })),
                    ),
            )
        })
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

impl AgentRightPane {
    pub(super) fn probe_dev_servers_async(&mut self, cx: &mut Context<Self>) {
        if self.dev_probe_task.is_some() {
            return;
        }
        self.dev_probe_task = Some(cx.spawn(async move |this, cx| {
            use crate::browser::{COMMON_DEV_PORTS, cached_local_dev_servers};
            let ports = cx
                .background_executor()
                .spawn(async { cached_local_dev_servers(COMMON_DEV_PORTS, false) })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.dev_probe_task = None;
                if pane.detected_dev_ports != ports {
                    pane.detected_dev_ports = ports;
                    cx.notify();
                }
            });
        }));
    }
}
