//! `sage-ui-refresh` `40px` workbench TitleBar (`App.dc.html` exact anchor geometry).
//!
//! Left: Sidebar toggle (`Ctrl+B`), Back/Forward (`Alt+Left/Right`), collapsed Search (`Ctrl+K`),
//! active project / split status. Right: Terminal, Theme, Notices, Files & preview toggle
//! (with `#4C9DF3` indicator dot when closed), and D0 `[ Agent | Editor ]` radio group.

use gpui::{
    App, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, IconName, Selectable as _, Sizable as _, TitleBar, h_flex};
use sage_domain::chat::WorkbenchWindowMode;
use sage_workbench_store::UiTheme;

use crate::state::{ActiveOverlay, WorkbenchState};
use crate::theme::SagePalette;

const MOD_KEY: &str = if cfg!(target_os = "macos") {
    "Cmd"
} else {
    "Ctrl"
};

/// Toggles Dark / Light appearance, updates `gpui_component::Theme`, and persists via `SettingsStore`.
pub(crate) fn toggle_theme(state: &Entity<WorkbenchState>, window: &mut Window, cx: &mut App) {
    let next = state.update(cx, |s, cx| {
        let next = match s.theme {
            UiTheme::Light => UiTheme::Dark,
            UiTheme::Dark | UiTheme::System => UiTheme::Light,
        };
        s.theme = next;
        let mut appearance = s.runtime.settings().ui_appearance().unwrap_or_default();
        appearance.theme = next;
        let _ = s.runtime.settings().set_ui_appearance(appearance);
        cx.notify();
        next
    });
    crate::theme::apply_sage_theme(next, Some(window), cx);
}

struct LeftBarSnapshot<'a> {
    project_name: &'a str,
    sidebar_collapsed: bool,
    can_back: bool,
    can_fwd: bool,
    is_split: bool,
}

/// Renders the `40px` TitleBar matching `App.dc.html`.
pub(crate) fn render_titlebar(state: &Entity<WorkbenchState>, cx: &App) -> impl IntoElement {
    let snap = state.read(cx);
    let palette = SagePalette::for_ui_theme(snap.theme);
    let mode = snap.window_mode;
    let right_pane_open = snap.right_pane_open;
    let has_resources = !snap.turn_changes.is_empty();
    let terminal_open = snap.terminal_open;
    let project_name = snap
        .active_project
        .as_ref()
        .map(|p| p.name.clone())
        .unwrap_or_else(|| "Sage".to_owned());
    let left = LeftBarSnapshot {
        project_name: &project_name,
        sidebar_collapsed: snap.sidebar_collapsed,
        can_back: snap.can_navigate_back(),
        can_fwd: snap.can_navigate_forward(),
        is_split: snap.split_chats.is_some(),
    };

    TitleBar::new()
        .h(px(40.0))
        .bg(palette.window)
        .border_b_0()
        .child(render_left_section(state, left, palette))
        .child(render_right_section(
            state,
            mode,
            right_pane_open,
            has_resources,
            terminal_open,
            palette,
        ))
}

fn render_left_section(
    state: &Entity<WorkbenchState>,
    left: LeftBarSnapshot<'_>,
    palette: SagePalette,
) -> impl IntoElement {
    let LeftBarSnapshot {
        project_name,
        sidebar_collapsed,
        can_back,
        can_fwd,
        is_split,
    } = left;
    let side_state = state.clone();
    let back_state = state.clone();
    let fwd_state = state.clone();
    let search_state = state.clone();

    h_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .items_center()
        .pl(px(10.0))
        .child(
            h_flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(2.0))
                .occlude()
                .child(
                    Button::new("titlebar-toggle-sidebar")
                        .ghost()
                        .xsmall()
                        .compact()
                        .icon(if sidebar_collapsed {
                            IconName::PanelLeftOpen
                        } else {
                            IconName::PanelLeftClose
                        })
                        .tooltip(format!("Toggle sidebar ({MOD_KEY}+B)"))
                        .on_click(move |_, _, cx| {
                            side_state.update(cx, |s, cx| {
                                s.sidebar_collapsed = !s.sidebar_collapsed;
                                cx.notify();
                            });
                        }),
                )
                .child(
                    Button::new("titlebar-nav-back")
                        .ghost()
                        .xsmall()
                        .compact()
                        .icon(IconName::ChevronLeft)
                        .disabled(!can_back)
                        .tooltip("Back (Alt+Left)")
                        .on_click(move |_, _, cx| {
                            back_state.update(cx, |s, cx| s.navigate_back(cx));
                        }),
                )
                .child(
                    Button::new("titlebar-nav-forward")
                        .ghost()
                        .xsmall()
                        .compact()
                        .icon(IconName::ChevronRight)
                        .disabled(!can_fwd)
                        .tooltip("Forward (Alt+Right)")
                        .on_click(move |_, _, cx| {
                            fwd_state.update(cx, |s, cx| s.navigate_forward(cx));
                        }),
                )
                .when(sidebar_collapsed, |this| {
                    this.child(
                        Button::new("titlebar-collapsed-search")
                            .ghost()
                            .xsmall()
                            .compact()
                            .icon(IconName::Search)
                            .tooltip(format!("Search chats ({MOD_KEY}+K)"))
                            .on_click(move |_, _, cx| {
                                search_state.update(cx, |s, cx| {
                                    s.overlay = Some(ActiveOverlay::ChatSearch);
                                    cx.notify();
                                });
                            }),
                    )
                }),
        )
        .child(
            h_flex()
                .ml(px(8.0))
                .items_center()
                .gap(px(6.0))
                .min_w_0()
                .child(div().size(px(7.0)).rounded_full().bg(palette.success))
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .truncate()
                        .child(if is_split {
                            format!("{project_name} · Split (2 chats)")
                        } else {
                            project_name.to_owned()
                        }),
                ),
        )
}

fn render_right_section(
    state: &Entity<WorkbenchState>,
    mode: WorkbenchWindowMode,
    right_pane_open: bool,
    has_resources: bool,
    terminal_open: bool,
    palette: SagePalette,
) -> impl IntoElement {
    let quick_state = state.clone();
    let pane_state = state.clone();
    let term_state = state.clone();
    let theme_state = state.clone();
    let notice_state = state.clone();

    h_flex()
        .flex_shrink_0()
        .h_full()
        .items_center()
        .gap(px(4.0))
        .pr_2()
        .occlude()
        .child(
            Button::new("titlebar-quick-open")
                .ghost()
                .xsmall()
                .compact()
                .icon(IconName::Search)
                .tooltip(format!("Quick Open ({MOD_KEY}+P)"))
                .on_click(move |_, _, cx| {
                    quick_state.update(cx, |s, cx| {
                        s.overlay = Some(ActiveOverlay::QuickOpen);
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("titlebar-terminal")
                .ghost()
                .xsmall()
                .compact()
                .icon(IconName::SquareTerminal)
                .selected(terminal_open)
                .tooltip(format!("Toggle Terminal ({MOD_KEY}+`)"))
                .on_click(move |_, _, cx| {
                    term_state.update(cx, |s, cx| {
                        s.terminal_open = !s.terminal_open;
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("titlebar-theme")
                .ghost()
                .xsmall()
                .compact()
                .icon(if palette.is_dark {
                    IconName::Sun
                } else {
                    IconName::Moon
                })
                .tooltip(format!("Toggle Dark / Light ({MOD_KEY}+Shift+L)"))
                .on_click(move |_, window, cx| {
                    toggle_theme(&theme_state, window, cx);
                }),
        )
        .child(
            Button::new("titlebar-notices")
                .ghost()
                .xsmall()
                .compact()
                .icon(IconName::Bell)
                .tooltip(format!("Overview & activity ({MOD_KEY}+Alt+O)"))
                .on_click(move |_, _, cx| {
                    notice_state.update(cx, |s, cx| {
                        s.overlay = if s.overlay == Some(ActiveOverlay::Overview) {
                            None
                        } else {
                            Some(ActiveOverlay::Overview)
                        };
                        cx.notify();
                    });
                }),
        )
        .when(mode == WorkbenchWindowMode::Agent, |this| {
            this.child(
                div()
                    .relative()
                    .child(
                        Button::new("titlebar-right-pane")
                            .ghost()
                            .xsmall()
                            .compact()
                            .icon(if right_pane_open {
                                IconName::PanelRightClose
                            } else {
                                IconName::PanelRightOpen
                            })
                            .selected(right_pane_open)
                            .tooltip(if right_pane_open {
                                "Hide files & preview"
                            } else {
                                "Show files & preview"
                            })
                            .on_click(move |_, _, cx| {
                                pane_state.update(cx, |s, cx| {
                                    s.right_pane_open = !s.right_pane_open;
                                    if !s.right_pane_open {
                                        s.right_pane_expanded = false;
                                    }
                                    cx.notify();
                                });
                            }),
                    )
                    .when(!right_pane_open && has_resources, |wrap| {
                        wrap.child(
                            div()
                                .absolute()
                                .top(px(3.0))
                                .right(px(3.0))
                                .size(px(6.0))
                                .rounded_full()
                                .bg(palette.accent),
                        )
                    }),
            )
        })
        .child(render_mode_toggle(state, mode, palette))
}

fn render_mode_toggle(
    state: &Entity<WorkbenchState>,
    active_mode: WorkbenchWindowMode,
    palette: SagePalette,
) -> impl IntoElement {
    h_flex()
        .flex_shrink_0()
        .items_center()
        .p(px(2.0))
        .mx(px(4.0))
        .rounded(px(8.0))
        .bg(palette.row_hover)
        .child(render_mode_pill(
            "mode-toggle-agent",
            "Agent",
            active_mode == WorkbenchWindowMode::Agent,
            WorkbenchWindowMode::Agent,
            state.clone(),
            palette,
        ))
        .child(render_mode_pill(
            "mode-toggle-editor",
            "Editor",
            active_mode == WorkbenchWindowMode::Editor,
            WorkbenchWindowMode::Editor,
            state.clone(),
            palette,
        ))
}

fn render_mode_pill(
    id: &'static str,
    label: &'static str,
    active: bool,
    target_mode: WorkbenchWindowMode,
    state: Entity<WorkbenchState>,
    palette: SagePalette,
) -> impl IntoElement {
    h_flex()
        .id(id)
        .h(px(24.0))
        .items_center()
        .px(px(12.0))
        .rounded(px(6.0))
        .text_xs()
        .cursor_pointer()
        .when(active, |this| {
            this.bg(palette.row_selected)
                .text_color(palette.text_primary)
        })
        .when(!active, |this| {
            this.text_color(palette.text_muted)
                .hover(|s| s.text_color(palette.text_primary))
        })
        .on_mouse_down(MouseButton::Left, |_, window, _| {
            window.prevent_default();
        })
        .on_click(move |_, _, cx| {
            state.update(cx, |s, cx| s.set_window_mode(target_mode, cx));
        })
        .child(label)
}
