//! Window close decision policy, background tray transitions, and calm Linear
//! quit confirmation modal when explicit quit is requested while agents work.

use gpui::{
    App, Entity, FontWeight, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, px, rgb,
};
use gpui_component::{h_flex, v_flex};

use crate::platform::TargetPlatform;
use crate::state::{ActiveOverlay, WorkbenchState};
use crate::theme::SagePalette;

use super::tray::{
    TrayController, ensure_native_window_visible_on_launch, extract_window_hwnd,
    hide_native_window, restore_native_window,
};

/// Pure outcome of a window-close (`X`) or explicit-quit (`Ctrl+Q` / tray Quit) request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAction {
    QuitNow,
    HideToTray { active_turns: usize },
    ConfirmQuit { active_turns: usize },
}

/// Decides whether closing or quitting should exit immediately, hide to the system tray,
/// or prompt the user with the quit confirmation modal.
pub fn decide_window_close(
    active_turns: usize,
    keep_in_tray_pref: bool,
    explicit_quit: bool,
) -> CloseAction {
    decide_window_close_for_platform(active_turns, keep_in_tray_pref, explicit_quit, true)
}

/// Platform-aware close policy: when `has_system_tray` is `false` (macOS/Linux where no native
/// tray icon exists), window close never returns a no-op `HideToTray`; it confirms when turns are
/// active and quits cleanly otherwise.
pub fn decide_window_close_for_platform(
    active_turns: usize,
    keep_in_tray_pref: bool,
    explicit_quit: bool,
    has_system_tray: bool,
) -> CloseAction {
    if explicit_quit || !has_system_tray {
        if active_turns == 0 {
            CloseAction::QuitNow
        } else {
            CloseAction::ConfirmQuit { active_turns }
        }
    } else if active_turns > 0 || keep_in_tray_pref {
        CloseAction::HideToTray { active_turns }
    } else {
        CloseAction::QuitNow
    }
}

/// Live Windows system tray hover tooltip text.
pub fn tray_tooltip_text(active_turns: usize) -> String {
    match active_turns {
        0 => "Sage".to_owned(),
        1 => "Sage — 1 agent working".to_owned(),
        n => format!("Sage — {n} agents working"),
    }
}

/// Disabled status line displayed inside the tray right-click menu.
pub fn tray_status_menu_label(active_turns: usize) -> String {
    match active_turns {
        0 => "No active agents".to_owned(),
        1 => "1 active agent".to_owned(),
        n => format!("{n} active agents"),
    }
}

/// Hides the desktop window to the system tray and puts ambient animations to sleep.
pub(crate) fn hide_window_to_tray(window: &Window, active_turns: usize, cx: &App) {
    if let Some(tray) = cx.try_global::<TrayController>() {
        tray.0.update_active_turns(active_turns);
    }
    sage_acp_core::visibility::set_window_minimized(true);
    hide_native_window(extract_window_hwnd(window));
}

/// Pure startup window presentation policy: a fresh launch must never remain
/// minimized (`IsIconic`) or hidden, while preserving a visible normal/maximized window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchWindowAction {
    KeepVisible,
    RestoreFromMinimized,
    ShowNormal,
}

pub fn decide_launch_window_action(is_iconic: bool, is_visible: bool) -> LaunchWindowAction {
    if is_iconic {
        LaunchWindowAction::RestoreFromMinimized
    } else if !is_visible {
        LaunchWindowAction::ShowNormal
    } else {
        LaunchWindowAction::KeepVisible
    }
}

/// Startup guard ensuring a fresh desktop launch is visible, active, never minimized,
/// and preserves maximized state when restored from saved placement.
pub fn ensure_window_visible_on_launch_with_state(window: &mut Window, want_maximized: bool) {
    ensure_native_window_visible_on_launch(extract_window_hwnd(window), want_maximized);
    window.activate_window();
    sage_acp_core::visibility::set_window_minimized(false);
}

/// Restores a tray-hidden or minimized window to the foreground and wakes animations.
pub fn restore_window_from_tray(window: &mut Window) {
    sage_acp_core::visibility::set_window_minimized(false);
    restore_native_window(extract_window_hwnd(window));
    window.activate_window();
}

/// `window.on_window_should_close` handler: hides to tray instead of killing active agents.
pub fn handle_window_should_close(
    state: &Entity<WorkbenchState>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let (active_turns, keep_in_tray, runtime) = {
        let s = state.read(cx);
        (s.active_turn_count(), s.keep_in_tray, s.runtime.clone())
    };
    super::window_placement::persist_window_placement(&runtime, window, None);
    match decide_window_close_for_platform(
        active_turns,
        keep_in_tray,
        false,
        TargetPlatform::CURRENT.has_system_tray(),
    ) {
        CloseAction::HideToTray { active_turns } => {
            hide_window_to_tray(window, active_turns, cx);
            false
        }
        CloseAction::QuitNow => {
            cx.quit();
            true
        }
        CloseAction::ConfirmQuit { active_turns } => {
            state.update(cx, |s, cx| {
                s.confirm_quit_active_turns = active_turns;
                s.overlay = Some(ActiveOverlay::ConfirmQuit);
                cx.notify();
            });
            false
        }
    }
}

/// Handles explicit quit requests (`Ctrl+Q` / tray `"Quit Sage"`).
pub fn handle_explicit_quit(state: &Entity<WorkbenchState>, window: &mut Window, cx: &mut App) {
    let (active_turns, keep_in_tray, runtime) = {
        let s = state.read(cx);
        (s.active_turn_count(), s.keep_in_tray, s.runtime.clone())
    };
    super::window_placement::persist_window_placement(&runtime, window, None);
    match decide_window_close_for_platform(
        active_turns,
        keep_in_tray,
        true,
        TargetPlatform::CURRENT.has_system_tray(),
    ) {
        CloseAction::QuitNow => cx.quit(),
        CloseAction::ConfirmQuit { active_turns } => {
            restore_window_from_tray(window);
            state.update(cx, |s, cx| {
                s.confirm_quit_active_turns = active_turns;
                s.overlay = Some(ActiveOverlay::ConfirmQuit);
                cx.notify();
            });
        }
        CloseAction::HideToTray { active_turns } => {
            hide_window_to_tray(window, active_turns, cx);
        }
    }
}

/// Calm Linear confirmation dialog shown on explicit quit while agents are running.
pub(crate) fn render_confirm_quit_modal(
    state: &Entity<WorkbenchState>,
    active_turns: usize,
    palette: SagePalette,
) -> impl IntoElement {
    let count = active_turns.max(1);
    let title = if count == 1 {
        "1 agent is still working".to_owned()
    } else {
        format!("{count} agents are still working")
    };
    let bg = if palette.is_dark {
        rgb(0x1A1A1B).into()
    } else {
        palette.popover
    };
    let cancel_state = state.clone();
    let quit_state = state.clone();
    let tray_state = state.clone();
    let danger_border = palette.danger.opacity(0.42);

    let has_tray = TargetPlatform::CURRENT.has_system_tray();
    let tray_btn = has_tray.then(|| {
        h_flex()
            .id("confirm-quit-tray")
            .h(px(30.0))
            .px(px(13.0))
            .items_center()
            .rounded(px(7.0))
            .bg(palette.accent)
            .cursor_pointer()
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(palette.text_inverse)
            .hover(move |s| s.bg(palette.accent_hover))
            .on_click(move |_, window, cx| {
                let active = tray_state.update(cx, |s, cx| {
                    s.overlay = None;
                    let n = s.active_turn_count();
                    cx.notify();
                    n
                });
                hide_window_to_tray(window, active, cx);
            })
            .child("Keep in background")
    });

    v_flex()
        .id("confirm-quit-modal")
        .w(px(440.0))
        .rounded(px(12.0))
        .bg(bg)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .p(px(20.0))
        .gap(px(12.0))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .text_size(px(15.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_primary)
                .child(title),
        )
        .child(
            div()
                .text_size(px(13.0))
                .line_height(px(19.5))
                .text_color(palette.text_secondary)
                .child(if has_tray {
                    "Closing Sage completely will stop active turns. You can keep Sage running in the system tray instead."
                } else {
                    "Closing Sage will stop active turns."
                }),
        )
        .child(
            h_flex()
                .pt(px(8.0))
                .items_center()
                .justify_end()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .id("confirm-quit-cancel")
                        .h(px(30.0))
                        .px(px(12.0))
                        .items_center()
                        .rounded(px(7.0))
                        .cursor_pointer()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_secondary)
                        .hover(move |s| s.bg(palette.fill_soft).text_color(palette.text_primary))
                        .on_click(move |_, _, cx| {
                            cancel_state.update(cx, |s, cx| {
                                s.overlay = None;
                                cx.notify();
                            });
                        })
                        .child("Cancel"),
                )
                .child(
                    h_flex()
                        .id("confirm-quit-stop")
                        .h(px(30.0))
                        .px(px(12.0))
                        .items_center()
                        .rounded(px(7.0))
                        .border_1()
                        .border_color(danger_border)
                        .cursor_pointer()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.danger)
                        .hover(move |s| s.bg(palette.danger_surface))
                        .on_click(move |_, _, cx| {
                            quit_state.update(cx, |s, _| {
                                s.overlay = None;
                            });
                            cx.quit();
                        })
                        .child("Stop & quit"),
                )
                .children(tray_btn),
        )
}
