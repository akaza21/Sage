//! Window close decision policy, background tray transitions, and calm Linear
//! quit confirmation modal when explicit quit is requested while agents work.

use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{App, Entity, FocusHandle, Styled as _, Window, prelude::FluentBuilder as _};
use gpui_component::{Icon, IconName};

use crate::platform::TargetPlatform;
use crate::state::{ActiveOverlay, UnsavedFiles, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{ButtonTone, Dialog};
use crate::updater::{InstallReceipt, StagedUpdate, UpdateError, now_epoch_ms};

pub use super::single_instance::shutdown_watchdog_limit;
use super::tray::{
    TrayController, ensure_native_window_visible_on_launch, extract_window_hwnd,
    hide_native_window, hide_native_window_at_once, restore_native_window,
};

/// Pure outcome of a window-close (`X`) or explicit-quit (`Ctrl+Q` / tray Quit) request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAction {
    QuitNow,
    HideToTray,
    ConfirmQuit,
}

/// Platform-aware close policy: when `has_system_tray` is `false` (macOS/Linux where no native
/// tray icon exists), window close never returns a no-op `HideToTray`; it confirms when agents or
/// Git work or files are unsaved, and quits cleanly otherwise.
pub fn decide_window_close_for_platform(
    running: usize,
    unsaved_files: usize,
    keep_in_tray_pref: bool,
    explicit_quit: bool,
    has_system_tray: bool,
) -> CloseAction {
    let can_hide = has_system_tray && !explicit_quit;
    if can_hide && (running > 0 || keep_in_tray_pref) {
        CloseAction::HideToTray
    } else if running > 0 || unsaved_files > 0 {
        CloseAction::ConfirmQuit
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

static ALLOW_PROCESS_EXIT_ON_STALL: AtomicBool = AtomicBool::new(false);

pub fn enable_shutdown_stall_guard() {
    ALLOW_PROCESS_EXIT_ON_STALL.store(true, Ordering::Relaxed);
}

fn quit(state: &Entity<WorkbenchState>, window: &Window, cx: &mut App) {
    if ALLOW_PROCESS_EXIT_ON_STALL.swap(false, Ordering::AcqRel) {
        let limit = shutdown_watchdog_limit();
        let _ = std::thread::Builder::new()
            .name("sage-quit-watchdog".into())
            .spawn(move || {
                std::thread::sleep(limit);
                tracing::warn!("sage shutdown stalled; forcing exit");
                std::process::exit(0);
            });
    }
    let hwnd = extract_window_hwnd(window);
    state.update(cx, WorkbenchState::start_quitting);
    let state = state.clone();
    cx.spawn(async move |cx| {
        hide_native_window_at_once(hwnd);
        WorkbenchState::finish_last_work(&state, cx).await;
        cx.update(|cx| cx.quit());
    })
    .detach();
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

struct ConfirmQuitTerminals(bool);
impl gpui::Global for ConfirmQuitTerminals {}

struct PendingUpdateApply(Option<StagedUpdate>);
impl gpui::Global for PendingUpdateApply {}

pub(super) fn confirm_quit_protects_terminals(cx: &App) -> bool {
    cx.try_global::<ConfirmQuitTerminals>()
        .is_some_and(|flag| flag.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateQuitOutcome {
    Quitting,
    Confirming,
}

pub(crate) fn clear_pending_update_apply(cx: &mut App) {
    cx.set_global(ConfirmQuitTerminals(false));
    cx.set_global(PendingUpdateApply(None));
}

pub fn take_pending_update_apply(cx: &mut App) -> Option<StagedUpdate> {
    if !cx.has_global::<PendingUpdateApply>() {
        return None;
    }
    cx.global_mut::<PendingUpdateApply>().0.take()
}

pub fn finish_pending_update_swap(profile_dir: &std::path::Path, staged: StagedUpdate) {
    let Ok(target_exe) = crate::updater::apply::current_exe_for_update() else {
        tracing::error!("cannot determine current executable for update swap");
        return;
    };
    let pid = std::process::id();
    let receipt = InstallReceipt {
        from_version: env!("CARGO_PKG_VERSION").to_owned(),
        target_version: staged.version.clone(),
        target_sha256: staged.binary_sha256.clone(),
        target_exe: target_exe.display().to_string(),
        staged_dir: staged.staged_dir.display().to_string(),
        started_at_ms: now_epoch_ms(),
    };
    if let Err(err) = crate::updater::staging::write_install_receipt(profile_dir, &receipt) {
        tracing::error!("failed writing update install receipt: {err}");
        crate::updater::apply::relaunch_after_swap_error(&target_exe, pid);
        return;
    }
    if let Err(err) =
        crate::updater::apply::spawn_detached_update_swapper(&target_exe, &staged, pid)
    {
        tracing::error!("failed launching detached update swapper: {err}");
        // Keep the install receipt so the relaunched process reconciles the failed update into a toast.
        crate::updater::apply::relaunch_after_swap_error(&target_exe, pid);
    }
}

pub fn request_quit_for_update(
    state: &Entity<WorkbenchState>,
    staged: StagedUpdate,
    window: &mut Window,
    cx: &mut App,
) -> Result<UpdateQuitOutcome, UpdateError> {
    let target_exe = crate::updater::apply::current_exe_for_update()?;
    crate::updater::apply::ensure_install_dir_writable(&target_exe)?;
    cx.set_global(PendingUpdateApply(Some(staged)));
    match close(state, true, true, true, window, cx) {
        CloseAction::QuitNow => Ok(UpdateQuitOutcome::Quitting),
        CloseAction::ConfirmQuit | CloseAction::HideToTray => Ok(UpdateQuitOutcome::Confirming),
    }
}

/// `window.on_window_should_close` handler: hides to tray instead of killing active agents.
pub fn handle_window_should_close(
    state: &Entity<WorkbenchState>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let runtime = state.read(cx).runtime.clone();
    matches!(
        close(state, false, false, false, window, cx),
        CloseAction::QuitNow
    ) && runtime.connected_remote_host_ids().is_empty()
}

/// Handles explicit quit requests (`Ctrl+Q` / tray `"Quit Sage"`).
pub fn handle_explicit_quit(state: &Entity<WorkbenchState>, window: &mut Window, cx: &mut App) {
    let _ = close(state, true, false, false, window, cx);
}

/// Handles replacement handoff requests from another Sage binary, protecting open terminals too.
pub fn handle_replace_request(state: &Entity<WorkbenchState>, window: &mut Window, cx: &mut App) {
    let _ = close(state, true, true, false, window, cx);
}

fn close(
    state: &Entity<WorkbenchState>,
    explicit_quit: bool,
    protect_terminals: bool,
    keep_pending_update: bool,
    window: &mut Window,
    cx: &mut App,
) -> CloseAction {
    if !keep_pending_update {
        clear_pending_update_apply(cx);
    }
    let s = state.read(cx);
    super::window_placement::persist_window_placement(&s.runtime, window);
    let active_turns = s.active_turn_count();
    let terminals = if protect_terminals {
        s.runtime.active_terminal_count()
    } else {
        0
    };
    let running = active_turns + s.runtime.running_git_writers() + terminals;
    let action = decide_window_close_for_platform(
        running,
        s.unsaved_files().count,
        s.keep_in_tray,
        explicit_quit,
        TargetPlatform::CURRENT.has_system_tray(),
    );
    match action {
        CloseAction::HideToTray => hide_window_to_tray(window, active_turns, cx),
        CloseAction::QuitNow => quit(state, window, cx),
        CloseAction::ConfirmQuit => {
            if explicit_quit {
                restore_window_from_tray(window);
            }
            cx.set_global(ConfirmQuitTerminals(protect_terminals));
            state.update(cx, |s, cx| {
                s.confirm_quit_running = running;
                s.show_overlay(ActiveOverlay::ConfirmQuit, cx);
            });
        }
    }
    action
}

pub(super) fn quit_once_everything_is_saved(
    state: &Entity<WorkbenchState>,
    window: &Window,
    cx: &mut App,
) {
    let s = state.read(cx);
    let blocking_terminals = if confirm_quit_protects_terminals(cx) {
        s.runtime.active_terminal_count()
    } else {
        0
    };
    if s.overlay == Some(ActiveOverlay::ConfirmQuit)
        && s.confirm_quit_running == 0
        && s.active_turn_count() + s.runtime.running_git_writers() + blocking_terminals == 0
        && s.unsaved_files().count == 0
    {
        cx.set_global(ConfirmQuitTerminals(false));
        state.update(cx, |s, _| s.overlay = None);
        quit(state, window, cx);
    }
}

/// Title and detail of the quit question.
pub fn confirm_quit_text(
    active_turns: usize,
    git_is_writing: bool,
    unsaved: &UnsavedFiles,
    has_tray: bool,
) -> (String, String) {
    confirm_quit_text_with_terminals(active_turns, 0, git_is_writing, unsaved, has_tray)
}

/// Title and detail of the quit question, including open terminals when replacing a running build.
pub fn confirm_quit_text_with_terminals(
    active_turns: usize,
    active_terminals: usize,
    git_is_writing: bool,
    unsaved: &UnsavedFiles,
    has_tray: bool,
) -> (String, String) {
    let files = match unsaved.count {
        1 => "1 file is not saved".to_owned(),
        n => format!("{n} files are not saved"),
    };
    let terminals = match active_terminals {
        1 => "1 terminal is still open".to_owned(),
        n => format!("{n} terminals are still open"),
    };
    let title = match active_turns {
        0 if git_is_writing => "Git is still working".to_owned(),
        0 if active_terminals > 0 => terminals.clone(),
        0 if unsaved.count > 0 => files.clone(),
        0 => {
            return (
                "The work has finished".to_owned(),
                "Quitting Sage now stops nothing.".to_owned(),
            );
        }
        1 => "1 agent is still working".to_owned(),
        n => format!("{n} agents are still working"),
    };
    let mut detail = Vec::new();
    if active_turns > 0 {
        detail.push(if has_tray {
            "Closing Sage completely will stop active turns.".to_owned()
        } else {
            "Closing Sage will stop active turns.".to_owned()
        });
        if git_is_writing {
            detail.push("Git is still working.".to_owned());
        }
    }
    if active_terminals > 0 {
        if title != terminals {
            detail.push(format!("{terminals}."));
        }
        detail.push("Closing Sage will stop running terminal processes.".to_owned());
    }
    if git_is_writing {
        detail.push("Quitting now can leave files half changed.".to_owned());
    }
    if unsaved.count > 0 {
        if title != files {
            detail.push(format!("{files}."));
        }
        detail.push(format!(
            "Quitting loses the changes in {}.",
            unsaved.folders.join(", ")
        ));
    }
    if has_tray {
        detail.push("You can keep Sage running in the system tray instead.".to_owned());
    }
    (title, detail.join(" "))
}

pub(crate) fn render_confirm_quit_modal(
    state: &Entity<WorkbenchState>,
    active_turns: usize,
    active_terminals: usize,
    git_is_writing: bool,
    unsaved: &UnsavedFiles,
    focus: FocusHandle,
    palette: SagePalette,
) -> Dialog {
    let has_tray = TargetPlatform::CURRENT.has_system_tray();
    let (title, detail) = confirm_quit_text_with_terminals(
        active_turns,
        active_terminals,
        git_is_writing,
        unsaved,
        has_tray,
    );
    let quit_label = if active_turns > 0 || active_terminals > 0 || git_is_writing {
        "Stop & quit"
    } else if unsaved.count > 0 {
        "Quit without saving"
    } else {
        "Quit"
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
                clear_pending_update_apply(cx);
                let active = tray_state.update(cx, |s, cx| {
                    s.close_overlay(cx);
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
            quit(&quit_state, window, cx);
        },
    )
    .button(
        "confirm-quit-cancel",
        "Cancel",
        ButtonTone::Plain,
        move |_, cx| {
            clear_pending_update_apply(cx);
            cancel_state.update(cx, |s, cx| s.close_overlay(cx));
        },
    )
}
