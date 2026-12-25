//! New tab launcher (`F2`, `F5`): "Search files or enter a URL" box, "Open" equal-size tiles
//! with small top-left glyph and label below, Pinned Apps, and Active chats.

use gpui::{
    AnyElement, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};
use gpui_component::input::Input;
use gpui_component::scroll::Scrollbar;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};

use crate::state::{AgentRightPaneMode, RightPaneLens, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{KeyboardStop as _, follow_keyboard};

use super::AgentRightPane;
use super::new_tab_lists::{render_new_tab_suggestions_overlay, render_pinned_apps};

const NEW_TAB_PAD_X: f32 = 24.0;
const NEW_TAB_MAX_W: f32 = 580.0;
const TILE_MIN_W: f32 = 104.0;
const TILE_GAP: f32 = 10.0;

/// O-1: equal "Open" tile columns for the pane's resolved width — five across when
/// they fit, otherwise a balanced 3 + 2 or 2 + 2 + 1 grid, never a stretched last tile.
fn tile_columns(s: &WorkbenchState, viewport_w: f32) -> u16 {
    let (sidebar_w, plan) = s.resolve_agent_layout_with_overrides(viewport_w, None, None);
    let pane_w = match plan.right_mode {
        AgentRightPaneMode::Inline { width } | AgentRightPaneMode::OverlaySheet { width } => width,
        AgentRightPaneMode::Expanded | AgentRightPaneMode::Hidden => viewport_w - sidebar_w,
    };
    let tiles_w = (pane_w - 2.0 * NEW_TAB_PAD_X).min(NEW_TAB_MAX_W);
    let fits = |cols: f32| tiles_w >= cols * TILE_MIN_W + (cols - 1.0) * TILE_GAP;
    if fits(5.0) {
        5
    } else if fits(3.0) {
        3
    } else {
        2
    }
}

pub(super) fn render_new_tab(
    pane: &AgentRightPane,
    s: &WorkbenchState,
    p: &SagePalette,
    window: &Window,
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

    let tiles_grid = div()
        .grid()
        .grid_cols(tile_columns(s, f32::from(window.viewport_size().width)))
        .gap(px(TILE_GAP))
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
            open_tile("rp-nt-browser", IconName::Globe, "Browser", p).on_click(move |_, _, cx| {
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

    let search_overlay = pane
        .new_tab_search
        .focused
        .then(|| render_new_tab_suggestions_overlay(pane, &query, p, cx))
        .flatten();
    let pinned_section = render_pinned_apps(pinned_apps, p, cx);
    let ent_keys = cx.entity();

    let content = v_flex()
        .px(px(NEW_TAB_PAD_X))
        .py(px(28.0))
        .gap(px(22.0))
        .child(
            div()
                .relative()
                .w_full()
                .max_w(px(580.0))
                .mx_auto()
                .on_key_down(move |ev: &gpui::KeyDownEvent, _, cx| {
                    if ev.keystroke.key.eq_ignore_ascii_case("down") {
                        ent_keys.update(cx, |this, cx| this.step_new_tab_search(1, cx));
                        cx.stop_propagation();
                    } else if ev.keystroke.key.eq_ignore_ascii_case("up") {
                        ent_keys.update(cx, |this, cx| this.step_new_tab_search(-1, cx));
                        cx.stop_propagation();
                    } else if ev.keystroke.key.eq_ignore_ascii_case("escape") {
                        ent_keys.update(cx, |this, cx| this.close_new_tab_suggestions(cx));
                        cx.stop_propagation();
                    }
                })
                .child(
                    h_flex()
                        .id("rp-nt-search-box")
                        .debug_selector(|| "rp-nt-search-box".into())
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
                .when_some(search_overlay, |d, overlay| d.child(overlay)),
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
                                    .button_stop(format!("localhost:{port}"), p)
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
        });
    let st_ctrl_t = pane.state.clone();
    div()
        .key_context(crate::browser::keys::BROWSER_TAB_KEY_CONTEXT)
        .on_action(move |_: &crate::browser::keys::BrowserNewTab, _, cx| {
            st_ctrl_t.update(cx, |s, cx| {
                s.open_new_browser_tab(None, cx);
            });
        })
        .relative()
        .flex_1()
        .min_h_0()
        .child(follow_keyboard(
            v_flex().size_full().child(content),
            "rp-newtab-scroll",
            &pane.new_tab_search.scroll,
        ))
        .child(Scrollbar::vertical(&pane.new_tab_search.scroll))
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
        .debug_selector(move || id.into())
        .min_w_0()
        .h(px(82.0))
        .p(px(14.0))
        .justify_between()
        .rounded(px(12.0))
        .bg(p.subcard)
        .border_1()
        .border_color(p.hairline)
        .cursor_pointer()
        .hover(|h| h.bg(p.row_hover))
        .button_stop(label, p)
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
