//! Shows and hides the main window through Win32. Windows ignores a handle whose window is gone.

use gpui::Window;

pub fn extract_window_hwnd(window: &Window) -> isize {
    #[cfg(windows)]
    if let Ok(handle) = raw_window_handle::HasWindowHandle::window_handle(window)
        && let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw()
    {
        return win32.hwnd.get();
    }
    let _ = window;
    0
}

#[cfg(windows)]
mod win32 {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        IsIconic, IsWindowVisible, IsZoomed, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWMAXIMIZED,
        SW_SHOWNORMAL, SetForegroundWindow, ShowWindow, ShowWindowAsync,
    };

    use crate::shell::close_guard::{LaunchWindowAction, decide_launch_window_action};

    pub(crate) fn hide_native_window(hwnd: isize) {
        // SAFETY: Windows rejects `hwnd` if the window is already gone.
        let _ = unsafe { ShowWindowAsync(HWND(hwnd as _), SW_HIDE) };
    }

    pub(crate) fn hide_native_window_at_once(hwnd: isize) {
        // SAFETY: Windows rejects `hwnd` if the window is already gone.
        let _ = unsafe { ShowWindow(HWND(hwnd as _), SW_HIDE) };
    }

    pub(crate) fn is_native_window_minimized(hwnd: isize) -> bool {
        // SAFETY: Windows rejects `hwnd` if the window is already gone.
        unsafe { IsIconic(HWND(hwnd as _)) }.as_bool()
    }

    pub(crate) fn restore_native_window(hwnd: isize) {
        let command = if is_native_window_minimized(hwnd) {
            SW_RESTORE
        } else {
            SW_SHOW
        };
        // SAFETY: Windows rejects `hwnd` if the window is already gone.
        unsafe {
            let _ = ShowWindow(HWND(hwnd as _), command);
            let _ = SetForegroundWindow(HWND(hwnd as _));
        }
    }

    pub(crate) fn ensure_native_window_visible_on_launch(hwnd: isize, want_maximized: bool) {
        let window = HWND(hwnd as _);
        // SAFETY: Windows rejects `hwnd` if the window is already gone.
        unsafe {
            let is_visible = IsWindowVisible(window).as_bool();
            let command = match decide_launch_window_action(IsIconic(window).as_bool(), is_visible)
            {
                LaunchWindowAction::KeepVisible => {
                    (want_maximized && !IsZoomed(window).as_bool()).then_some(SW_SHOWMAXIMIZED)
                }
                _ if want_maximized => Some(SW_SHOWMAXIMIZED),
                LaunchWindowAction::RestoreFromMinimized => Some(SW_RESTORE),
                LaunchWindowAction::ShowNormal => Some(SW_SHOWNORMAL),
            };
            if let Some(command) = command {
                let _ = ShowWindow(window, command);
            }
            let _ = SetForegroundWindow(window);
        }
    }
}

#[cfg(not(windows))]
mod win32 {
    pub(crate) fn hide_native_window(_: isize) {}
    pub(crate) fn hide_native_window_at_once(_: isize) {}
    pub(crate) fn is_native_window_minimized(_: isize) -> bool {
        false
    }
    pub(crate) fn restore_native_window(_: isize) {}
    pub(crate) fn ensure_native_window_visible_on_launch(_: isize, _: bool) {}
}

pub(crate) use win32::*;
