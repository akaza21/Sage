//! Window close decision policy, background tray transitions, and calm Linear
//! quit confirmation modal when explicit quit is requested while agents work.

use gpui::{App, Entity, FocusHandle, Styled as _, Window, prelude::FluentBuilder as _};
use gpui_component::{Icon, IconName};

use crate::platform::TargetPlatform;
use crate::state::{ActiveOverlay, UnsavedFiles, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{ButtonTone, Dialog};

use super::tray::{
    TrayController, ensure_native_window_visible_on_launch, extract_window_hwnd,
    hide_native_window, hide_native_window_at_once, restore_native_window,
};

/// Pure outcome of a window-close (`X`) or explicit-quit (`Ctrl+Q` / tray Quit) request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAction {
    QuitNow,
    HideToTray { active_turns: usize },
    ConfirmQuit { active_turns: usize },
}

/// Platform-aware close policy: when `has_system_tray` is `false` (macOS/Linux where no native
/// tray icon exists), window close never returns a no-op `HideToTray`; it confirms when turns are
/// active or files are unsaved, and quits cleanly otherwise.
pub fn decide_window_close_for_platform(
    active_turns: usize,
    unsaved_files: usize,
    keep_in_tray_pref: bool,
    explicit_quit: bool,
    has_system_tray: bool,
) -> CloseAction {
    let can_hide = has_system_tray && !explicit_quit;
    if can_hide && (active_turns > 0 || keep_in_tray_pref) {
        CloseAction::HideToTray { active_turns }
    } else if active_turns > 0 || unsaved_files > 0 {
        CloseAction::ConfirmQuit { active_turns }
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

fn quit(window: &Window, cx: &App) {
    let hwnd = extract_window_hwnd(window);
    cx.spawn(async move |cx| {
        hide_native_window_at_once(hwnd);
        cx.update(|cx| cx.quit());
    })
    .detach();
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
    let (active_turns, unsaved_files, keep_in_tray, runtime) = {
        let s = state.read(cx);
        (
            s.active_turn_count(),
            s.unsaved_files().count,
            s.keep_in_tray,
            s.runtime.clone(),
        )
    };
    super::window_placement::persist_window_placement(&runtime, window, None);
    match decide_window_close_for_platform(
        active_turns,
        unsaved_files,
        keep_in_tray,
        false,
        TargetPlatform::CURRENT.has_system_tray(),
    ) {
        CloseAction::HideToTray { active_turns } => {
            hide_window_to_tray(window, active_turns, cx);
            false
        }
        CloseAction::QuitNow => {
            quit(window, cx);
            true
        }
        CloseAction::ConfirmQuit { active_turns } => {
            state.update(cx, |s, cx| {
                s.overlay = Some(ActiveOverlay::ConfirmQuit);
                s.confirm_quit_active_turns = active_turns;
                cx.notify();
            });
            false
        }
    }
}

/// Handles explicit quit requests (`Ctrl+Q` / tray `"Quit Sage"`).
pub fn handle_explicit_quit(state: &Entity<WorkbenchState>, window: &mut Window, cx: &mut App) {
    let (active_turns, unsaved_files, keep_in_tray, runtime) = {
        let s = state.read(cx);
        (
            s.active_turn_count(),
            s.unsaved_files().count,
            s.keep_in_tray,
            s.runtime.clone(),
        )
    };
    super::window_placement::persist_window_placement(&runtime, window, None);
    match decide_window_close_for_platform(
        active_turns,
        unsaved_files,
        keep_in_tray,
        true,
        TargetPlatform::CURRENT.has_system_tray(),
    ) {
        CloseAction::QuitNow => quit(window, cx),
        CloseAction::ConfirmQuit { active_turns } => {
            restore_window_from_tray(window);
            state.update(cx, |s, cx| {
                s.overlay = Some(ActiveOverlay::ConfirmQuit);
                s.confirm_quit_active_turns = active_turns;
                cx.notify();
            });
        }
        CloseAction::HideToTray { active_turns } => {
            hide_window_to_tray(window, active_turns, cx);
        }
    }
}

pub(super) fn quit_once_everything_is_saved(
    state: &Entity<WorkbenchState>,
    window: &Window,
    cx: &mut App,
) {
    let s = state.read(cx);
    if s.overlay == Some(ActiveOverlay::ConfirmQuit)
        && s.confirm_quit_active_turns == 0
        && s.active_turn_count() == 0
        && s.unsaved_files().count == 0
    {
        state.update(cx, |s, _| s.overlay = None);
        quit(window, cx);
    }
}

/// Title and detail of the quit question.
pub fn confirm_quit_text(
    active_turns: usize,
    unsaved: &UnsavedFiles,
    has_tray: bool,
) -> (String, String) {
    if active_turns == 0 && unsaved.count == 0 {
        return (
            "The agents have finished".to_owned(),
            "Quitting Sage now stops no work.".to_owned(),
        );
    }
    let files = match unsaved.count {
        1 => "1 file is not saved".to_owned(),
        n => format!("{n} files are not saved"),
    };
    let lost = format!(
        "Quitting loses the changes in {}.",
        unsaved.folders.join(", ")
    );
    let tray = "You can keep Sage running in the system tray instead.";
    if active_turns == 0 {
        return (
            files,
            if has_tray {
                format!("{lost} {tray}")
            } else {
                lost
            },
        );
    }
    let title = match active_turns {
        1 => "1 agent is still working".to_owned(),
        n => format!("{n} agents are still working"),
    };
    let mut detail = vec![if has_tray {
        "Closing Sage completely will stop active turns.".to_owned()
    } else {
        "Closing Sage will stop active turns.".to_owned()
    }];
    if unsaved.count > 0 {
        detail.push(format!("{files}. {lost}"));
    }
    if has_tray {
        detail.push(tray.to_owned());
    }
    (title, detail.join(" "))
}

pub(crate) fn render_confirm_quit_modal(
    state: &Entity<WorkbenchState>,
    active_turns: usize,
    unsaved: &UnsavedFiles,
    focus: FocusHandle,
    palette: SagePalette,
) -> Dialog {
    let has_tray = TargetPlatform::CURRENT.has_system_tray();
    let (title, detail) = confirm_quit_text(active_turns, unsaved, has_tray);
    let quit_label = if active_turns == 0 && unsaved.count == 0 {
        "Quit"
    } else if active_turns == 0 {
        "Quit without saving"
    } else {
        "Stop & quit"
    };
    let cancel_state = state.clone();
    let quit_state = state.clone();
    let tray_state = state.clone();

    Dialog {
        id: "confirm-quit-modal",
        icon: Icon::new(IconName::TriangleAlert).text_color(palette.warning),
        title: title.into(),
        detail: detail.into(),
        buttons: Vec::new(),
        focus,
        palette,
    }
    .when(has_tray, |dialog| {
        dialog.button(
            "confirm-quit-tray",
            "Keep in background",
            ButtonTone::Primary,
            move |window, cx| {
                let active = tray_state.update(cx, |s, cx| {
                    s.overlay = None;
                    cx.notify();
                    s.active_turn_count()
                });
                hide_window_to_tray(window, active, cx);
            },
        )
    })
    .button(
        "confirm-quit-stop",
        quit_label,
        ButtonTone::Danger,
        move |window, cx| {
            quit_state.update(cx, |s, _| {
                s.overlay = None;
                s.quit_without_saving();
            });
            quit(window, cx);
        },
    )
    .button(
        "confirm-quit-cancel",
        "Cancel",
        ButtonTone::Plain,
        move |_, cx| {
            cancel_state.update(cx, |s, cx| {
                s.overlay = None;
                cx.notify();
            });
        },
    )
}
