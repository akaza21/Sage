//! Exact `40px` workbench TitleBar shared by Surface, Agent, and Editor.

use gpui::{
    App, Entity, FontWeight, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Styled as _, Window, WindowControlArea, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;

use crate::platform::{TargetPlatform, label, titlebar_chrome};
use crate::state::{ActiveOverlay, SurfacePage, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::Labeled as _;

pub(crate) use super::titlebar_parts::toggle_theme;
use super::titlebar_parts::{
    SearchPill, WINDOW_CONTROLS_PX, active_title, chrome_icon_btn, editor_command_center_label,
    render_mode_toggle, render_search_pill, render_window_controls, svg_chrome_btn,
};

const PILL_ICON_ONLY_VIEWPORT_PX: f32 = 900.0;

fn render_left(
    state: &Entity<WorkbenchState>,
    snap: &WorkbenchState,
    palette: SagePalette,
    balance_px: f32,
) -> impl IntoElement {
    let is_agent = snap.window_mode == WorkbenchWindowMode::Agent;
    let collapsed = !snap.sidebar_open();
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
        .flex_basis(px(balance_px))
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
                        label("Toggle sidebar (Cmd+B)", "Toggle sidebar (Ctrl+B)"),
                        palette,
                    )
                    .on_click(move |_, _, cx| {
                        side_st.update(cx, |s, cx| s.toggle_sidebar(cx));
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
                        label("Back (Cmd+[)", "Back (Alt+Left)"),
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
                        label("Forward (Cmd+])", "Forward (Alt+Right)"),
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
                            label("Search chats (Cmd+K)", "Search chats (Ctrl+K)"),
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
                            label("New chat (Cmd+N)", "New chat (Ctrl+N)"),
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
    balance_px: f32,
) -> impl IntoElement {
    let mode = snap.window_mode;
    let has_threads = snap.has_threads();
    let is_agent = mode == WorkbenchWindowMode::Agent;
    let ov_open = snap.overview_visible();
    let right_open = snap.right_pane_open;
    let has_res = !snap.active_chat_edited_files(false).is_empty();
    let terminal_open = snap.terminal_open;
    let shows_new_thread =
        mode == WorkbenchWindowMode::Surface && snap.surface_page != SurfacePage::Now;
    let (ov_st, pane_st, term_st, new_st) =
        (state.clone(), state.clone(), state.clone(), state.clone());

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
                div().debug_selector(|| "titlebar-overview".into()).child(
                    svg_chrome_btn(
                        "titlebar-overview",
                        "chrome/chat-resources.svg",
                        16.0,
                        ov_open,
                        label("Overview (Cmd+Alt+O)", "Overview (Ctrl+Alt+O)"),
                        palette,
                    )
                    .on_click(move |_, window, cx| {
                        let was_open = ov_st.read(cx).overview_dock.popover_open;
                        let open_if_collapsed =
                            crate::popover::PopoverDismissRegistry::should_open_on_toggle(
                                "overview-popover",
                                was_open,
                                window,
                                cx,
                            );
                        ov_st.update(cx, |s, cx| s.toggle_overview_with(open_if_collapsed, cx));
                    }),
                ),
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
        .when(mode == WorkbenchWindowMode::Editor, |this| {
            this.child(
                svg_chrome_btn(
                    "titlebar-toggle-bottom-panel",
                    "chrome/panel-bottom.svg",
                    16.0,
                    terminal_open,
                    label(
                        "Toggle Bottom Panel (Cmd+J)",
                        "Toggle Bottom Panel (Ctrl+J)",
                    ),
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
        .when(shows_new_thread, |this| {
            this.child(
                Button::new("titlebar-new-thread")
                    .ghost()
                    .compact()
                    .h(px(28.0))
                    .px(px(10.0))
                    .mr(px(4.0))
                    .rounded(px(7.0))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .labeled(label("New thread (Cmd+N)", "New thread (Ctrl+N)"))
                    .child(
                        Icon::new(AssetIcon::SquarePen)
                            .size(px(15.0))
                            .text_color(palette.text_primary),
                    )
                    .child(div().text_color(palette.text_primary).child("New thread"))
                    .on_click(move |_, _, cx| {
                        new_st.update(cx, |s, cx| s.create_projectless_new_chat(cx));
                    }),
            )
        })
        .child(render_mode_toggle(state, mode, has_threads, palette));

    // Keep the outer spacer non-occluding so the empty right half of the
    // TitleBar remains draggable and double-click maximizable.
    h_flex()
        .flex_1()
        .flex_basis(px(balance_px))
        .h_full()
        .items_center()
        .justify_end()
        .child(controls)
}

/// Renders the `40px` TitleBar for all three levels with first-click
/// responsive Windows/Linux window controls even when the window starts unfocused.
pub(crate) fn render_titlebar(
    state: &Entity<WorkbenchState>,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let snap = state.read(cx);
    let palette = snap.palette();
    let is_editor = snap.window_mode == WorkbenchWindowMode::Editor;
    let search_pill = match snap.window_mode {
        WorkbenchWindowMode::Surface => Some(SearchPill {
            text: "Search threads".to_owned(),
            shortcut: label("Cmd+K", "Ctrl+K"),
            opens: ActiveOverlay::ChatSearch,
            icon_only: window.viewport_size().width < px(PILL_ICON_ONLY_VIEWPORT_PX),
        }),
        WorkbenchWindowMode::Agent => None,
        WorkbenchWindowMode::Editor => Some(SearchPill {
            text: editor_command_center_label(snap),
            shortcut: label("Cmd+P", "Ctrl+P"),
            opens: ActiveOverlay::QuickOpen,
            icon_only: false,
        }),
    };
    let chrome = titlebar_chrome(TargetPlatform::CURRENT);
    let window_controls_px = if chrome.show_custom_window_controls {
        WINDOW_CONTROLS_PX
    } else {
        0.0
    };

    h_flex()
        .id("sage-title-bar")
        .flex_shrink_0()
        .w_full()
        .h(px(chrome.height_px))
        .items_center()
        .bg(palette.window)
        .pl(px(chrome.left_inset_px))
        .when(is_editor, |bar| {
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
                .child(render_left(state, snap, palette, window_controls_px))
                .when_some(search_pill, |bar, pill| {
                    bar.child(render_search_pill(state, pill, window, palette))
                })
                .child(render_right(state, snap, palette, chrome.left_inset_px)),
        )
        .when(chrome.show_custom_window_controls, |bar| {
            bar.child(render_window_controls(state, window, palette))
        })
}
