//! Exact `40px` workbench TitleBar matching Sage's Agent & Editor chrome.

use gpui::{
    App, Entity, FontWeight, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Styled as _, Window, WindowControlArea, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;

use crate::state::{ActiveOverlay, WorkbenchState};
use crate::theme::SagePalette;

pub(crate) use super::titlebar_parts::toggle_theme;
use super::titlebar_parts::{
    MOD_KEY, active_title, chrome_icon_btn, editor_command_center_label, overview_count,
    render_editor_center, render_mode_toggle, render_window_controls, svg_chrome_btn,
};

fn render_left(
    state: &Entity<WorkbenchState>,
    snap: &WorkbenchState,
    palette: SagePalette,
) -> impl IntoElement {
    let is_agent = snap.window_mode == WorkbenchWindowMode::Agent;
    let collapsed = snap.sidebar_collapsed;
    let title = active_title(snap);
    let is_split = snap.split_chats.is_some();
    let (side_st, back_st, fwd_st, search_st, new_st) = (
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
    );

    let left_svg = if collapsed {
        "chrome/panel-left.svg"
    } else {
        "chrome/panel-left-open-filled.svg"
    };
    let can_back = snap.can_navigate_back();
    let can_fwd = snap.can_navigate_forward();
    h_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .items_center()
        .pl(px(8.0))
        .child(
            h_flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(2.0))
                .occlude()
                .child(
                    svg_chrome_btn(
                        "titlebar-toggle-sidebar",
                        left_svg,
                        16.0,
                        !collapsed,
                        format!("Toggle sidebar ({MOD_KEY}+B)"),
                        palette,
                    )
                    .on_click(move |_, _, cx| {
                        side_st.update(cx, |s, cx| {
                            s.sidebar_collapsed = !s.sidebar_collapsed;
                            cx.notify();
                        });
                    }),
                )
                .child(
                    chrome_icon_btn(
                        "titlebar-nav-back",
                        Icon::new(IconName::ArrowLeft).size(px(15.0)),
                        if can_back {
                            palette.text_secondary
                        } else {
                            palette.text_muted
                        },
                        false,
                        !can_back,
                        "Back (Alt+Left)",
                        palette,
                    )
                    .when(can_back, |b| {
                        b.on_click(move |_, _, cx| {
                            back_st.update(cx, |s, cx| s.navigate_back(cx));
                        })
                    }),
                )
                .child(
                    chrome_icon_btn(
                        "titlebar-nav-forward",
                        Icon::new(IconName::ArrowRight).size(px(15.0)),
                        if can_fwd {
                            palette.text_secondary
                        } else {
                            palette.text_muted
                        },
                        false,
                        !can_fwd,
                        "Forward (Alt+Right)",
                        palette,
                    )
                    .when(can_fwd, |b| {
                        b.on_click(move |_, _, cx| {
                            fwd_st.update(cx, |s, cx| s.navigate_forward(cx));
                        })
                    }),
                )
                .when(is_agent && collapsed, |row| {
                    row.child(
                        chrome_icon_btn(
                            "titlebar-chat-search",
                            Icon::new(IconName::Search).size(px(15.0)),
                            palette.text_secondary,
                            false,
                            false,
                            format!("Search chats ({MOD_KEY}+K)"),
                            palette,
                        )
                        .on_click(move |_, _, cx| {
                            search_st.update(cx, |s, cx| {
                                s.overlay = Some(ActiveOverlay::ChatSearch);
                                cx.notify();
                            });
                        }),
                    )
                    .child(
                        chrome_icon_btn(
                            "titlebar-new-chat",
                            Icon::new(AssetIcon::SquarePen).size(px(15.0)),
                            palette.text_secondary,
                            false,
                            false,
                            format!("New chat ({MOD_KEY}+N)"),
                            palette,
                        )
                        .on_click(move |_, _, cx| {
                            new_st.update(cx, |s, cx| {
                                s.create_projectless_new_chat(cx);
                            });
                        }),
                    )
                }),
        )
        .when(is_agent, |this| {
            this.child(
                div()
                    .ml(px(8.0))
                    .min_w_0()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.text_secondary)
                    .truncate()
                    .child(if is_split {
                        format!("{title} · Split (2 chats)")
                    } else {
                        title
                    }),
            )
        })
}

fn render_right(
    state: &Entity<WorkbenchState>,
    snap: &WorkbenchState,
    palette: SagePalette,
) -> impl IntoElement {
    let mode = snap.window_mode;
    let is_agent = mode == WorkbenchWindowMode::Agent;
    let ov_open = snap.overlay == Some(ActiveOverlay::Overview);
    let ov_count = overview_count(snap);
    let right_open = snap.right_pane_open;
    let has_res = !snap.active_chat_edited_files(false).is_empty();
    let terminal_open = snap.terminal_open;
    let (ov_st, pane_st, term_st) = (state.clone(), state.clone(), state.clone());

    let right_svg = if right_open {
        "chrome/panel-right-open-filled.svg"
    } else {
        "chrome/panel-right-close.svg"
    };
    let controls = h_flex()
        .flex_shrink_0()
        .h_full()
        .items_center()
        .gap(px(4.0))
        .pr(px(4.0))
        .occlude()
        .when(is_agent, |this| {
            this.child(
                div()
                    .relative()
                    .child(
                        svg_chrome_btn(
                            "titlebar-overview",
                            "chrome/chat-resources.svg",
                            16.0,
                            ov_open,
                            format!("Overview ({MOD_KEY}+Alt+O)"),
                            palette,
                        )
                        .on_click(move |_, _, cx| {
                            ov_st.update(cx, |s, cx| {
                                if s.overlay == Some(ActiveOverlay::Overview) {
                                    s.dismiss_overview_for_active_turn(cx);
                                } else {
                                    s.overlay = Some(ActiveOverlay::Overview);
                                    cx.notify();
                                }
                            });
                        }),
                    )
                    .when(ov_count > 0, |wrap| {
                        wrap.child(
                            div()
                                .absolute()
                                .top(px(1.0))
                                .right(px(1.0))
                                .min_w(px(14.0))
                                .h(px(14.0))
                                .px(px(3.0))
                                .rounded_full()
                                .bg(palette.accent)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(9.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_inverse)
                                .child(ov_count.to_string()),
                        )
                    }),
            )
            .child(
                div()
                    .relative()
                    .child(
                        svg_chrome_btn(
                            "titlebar-right-pane",
                            right_svg,
                            16.0,
                            right_open,
                            if right_open {
                                "Hide files & preview"
                            } else {
                                "Show files & preview"
                            },
                            palette,
                        )
                        .on_click(move |_, _, cx| {
                            pane_st.update(cx, |s, cx| {
                                let next_open = !s.right_pane_open;
                                s.set_right_pane(next_open, false, cx);
                            });
                        }),
                    )
                    .when(!right_open && has_res, |wrap| {
                        wrap.child(
                            div()
                                .absolute()
                                .top(px(4.0))
                                .right(px(4.0))
                                .size(px(6.0))
                                .rounded_full()
                                .bg(palette.accent),
                        )
                    }),
            )
        })
        .when(!is_agent, |this| {
            this.child(
                svg_chrome_btn(
                    "titlebar-toggle-bottom-panel",
                    "chrome/panel-bottom.svg",
                    16.0,
                    terminal_open,
                    format!("Toggle Bottom Panel ({MOD_KEY}+J)"),
                    palette,
                )
                .on_click(move |_, _, cx| {
                    term_st.update(cx, |s, cx| {
                        s.terminal_open = !s.terminal_open;
                        cx.notify();
                    });
                }),
            )
        })
        .child(render_mode_toggle(state, mode, palette));

    // Keep the outer spacer non-occluding so the empty right half of the
    // TitleBar remains draggable and double-click maximizable.
    h_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .items_center()
        .justify_end()
        .child(controls)
}

/// Renders the `40px` TitleBar matching Sage's Agent and Editor chrome with first-click
/// responsive Windows/Linux window controls even when the window starts unfocused.
pub(crate) fn render_titlebar(
    state: &Entity<WorkbenchState>,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let snap = state.read(cx);
    let palette = snap.palette();
    let is_agent = snap.window_mode == WorkbenchWindowMode::Agent;
    let editor_center = (!is_agent)
        .then(|| render_editor_center(state, editor_command_center_label(snap), palette));
    let is_macos = cfg!(target_os = "macos");

    h_flex()
        .id("sage-title-bar")
        .flex_shrink_0()
        .w_full()
        .h(px(40.0))
        .items_center()
        .bg(palette.window)
        .when(is_macos, |bar| bar.pl(px(72.0)))
        .when(is_agent, |bar| bar.border_b_0())
        .when(!is_agent, |bar| {
            bar.border_b_1().border_color(palette.hairline)
        })
        .child(
            h_flex()
                .id("sage-title-drag-area")
                .flex_1()
                .min_w_0()
                .h_full()
                .items_center()
                .justify_between()
                .window_control_area(WindowControlArea::Drag)
                .on_mouse_down(MouseButton::Left, |ev, window, _| {
                    // S-032: on Windows, `WindowControlArea::Drag` (`HTCAPTION`) already toggles
                    // maximize/restore natively on double-click; calling `zoom_window()` too would
                    // immediately toggle it right back.
                    if !window.default_prevented() && ev.click_count == 2 {
                        if cfg!(target_os = "macos") {
                            window.titlebar_double_click();
                        } else if !cfg!(target_os = "windows") {
                            window.zoom_window();
                        }
                    }
                })
                .child(render_left(state, snap, palette))
                .when_some(editor_center, |bar, center| bar.child(center))
                .child(render_right(state, snap, palette)),
        )
        .when(!is_macos, |bar| {
            bar.child(render_window_controls(state, window, palette))
        })
}
