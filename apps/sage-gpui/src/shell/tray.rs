//! Windows System Tray background residency (`Shell_NotifyIconW`) + hidden top-level
//! control window receiving left/right tray clicks and single-instance activation messages.
//! Provides clean no-op stubs on non-Windows platforms.

use std::path::Path;
use std::sync::Arc;
#[cfg(windows)]
use std::sync::Mutex;
#[cfg(windows)]
use std::sync::atomic::{AtomicIsize, Ordering};
#[cfg(windows)]
use std::thread::JoinHandle;

use gpui::{Global, Window};
use tokio::sync::mpsc;

#[cfg(windows)]
#[path = "tray_win32.rs"]
mod win_impl;

/// Commands emitted by the native system tray thread back into GPUI's foreground executor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    RestoreWindow,
    OpenNotifiedChat,
    RequestQuit,
}

/// GPUI global wrapper exposing the running `SystemTray` handle to shell views & modals.
pub struct TrayController(pub SystemTray);

impl Global for TrayController {}

/// Cloneable handle to the background Windows system tray icon and control message loop.
#[derive(Clone)]
pub struct SystemTray {
    #[cfg(windows)]
    inner: Arc<WindowsTrayInner>,
    #[cfg(not(windows))]
    _marker: Arc<()>,
}

#[cfg(windows)]
struct WindowsTrayInner {
    tray_hwnd: AtomicIsize,
    notice: Arc<Mutex<String>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

#[cfg(windows)]
impl Drop for WindowsTrayInner {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

impl SystemTray {
    /// Spawns the lightweight Win32 tray message loop and registers the Sage tray icon.
    pub fn start(
        profile_dir: &Path,
        main_hwnd: isize,
        initial_active_turns: usize,
        tx: mpsc::Sender<TrayCommand>,
    ) -> Self {
        #[cfg(windows)]
        {
            start_windows_tray(profile_dir, main_hwnd, initial_active_turns, tx)
        }
        #[cfg(not(windows))]
        {
            let _ = (profile_dir, main_hwnd, initial_active_turns, tx);
            Self {
                _marker: Arc::new(()),
            }
        }
    }

    /// Updates the live tray hover tooltip and right-click menu status count.
    pub fn update_active_turns(&self, active_turns: usize) {
        #[cfg(windows)]
        self.inner
            .post(win_impl::WM_SAGE_UPDATE_STATUS, active_turns);
        #[cfg(not(windows))]
        let _ = active_turns;
    }

    /// Shows a Windows notification; clicking it sends `TrayCommand::OpenNotifiedChat`.
    pub fn notify(&self, notice: &str) {
        #[cfg(windows)]
        {
            let mut shown = self
                .inner
                .notice
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            notice.clone_into(&mut shown);
            self.inner.post(win_impl::WM_SAGE_NOTIFY, 0);
        }
        #[cfg(not(windows))]
        let _ = notice;
    }

    /// Removes the tray icon (`NIM_DELETE`) and exits the tray message-pump thread cleanly.
    pub fn shutdown(&self) {
        #[cfg(windows)]
        {
            self.inner.shutdown_inner();
        }
    }
}

/// Extracts the Win32 `HWND` integer value from a GPUI `Window` (`0` on non-Windows/headless).
pub fn extract_window_hwnd(window: &Window) -> isize {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        HasWindowHandle::window_handle(window)
            .ok()
            .and_then(|h| match h.as_raw() {
                RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
                _ => None,
            })
            .unwrap_or(0)
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        0
    }
}

/// Hides the Win32 window asynchronously (`SW_HIDE`) without closing GPUI or re-entering WndProc.
pub(crate) fn hide_native_window(hwnd: isize) {
    #[cfg(windows)]
    if hwnd != 0 {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindowAsync};
        // SAFETY: `hwnd` is the live GPUI top-level window handle.
        unsafe {
            let _ = ShowWindowAsync(HWND(hwnd as _), SW_HIDE);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
    }
}

/// Hides the Win32 window before it returns. This runs its WndProc, so GPUI must not be updating.
pub(crate) fn hide_native_window_at_once(hwnd: isize) {
    #[cfg(windows)]
    if hwnd != 0 {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
        // SAFETY: Windows rejects `hwnd` if the window is already gone.
        unsafe {
            let _ = ShowWindow(HWND(hwnd as _), SW_HIDE);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
    }
}

/// Restores a hidden or minimized Win32 window (preserving maximized state) and foregrounds it.
pub(crate) fn restore_native_window(hwnd: isize) {
    #[cfg(windows)]
    if hwnd != 0 {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            IsIconic, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
        };
        // SAFETY: `hwnd` is the live GPUI top-level window handle.
        unsafe {
            let handle = HWND(hwnd as _);
            if IsIconic(handle).as_bool() {
                let _ = ShowWindow(handle, SW_RESTORE);
            } else {
                let _ = ShowWindow(handle, SW_SHOW);
            }
            let _ = SetForegroundWindow(handle);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
    }
}

/// Returns `true` when the native window is currently minimized (`IsIconic`).
pub(crate) fn is_native_window_minimized(hwnd: isize) -> bool {
    #[cfg(windows)]
    if hwnd != 0 {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::IsIconic;
        // SAFETY: `hwnd` is the live GPUI top-level window handle.
        return unsafe { IsIconic(HWND(hwnd as _)).as_bool() };
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
    }
    false
}

/// Ensures a freshly opened Win32 window is neither minimized (`IsIconic`) nor hidden,
/// preserving maximized placement when requested and overriding any inherited
/// `STARTUPINFO.wShowWindow` minimized flag from shell launchers.
pub(crate) fn ensure_native_window_visible_on_launch(hwnd: isize, want_maximized: bool) {
    #[cfg(windows)]
    if hwnd != 0 {
        use crate::shell::close_guard::{LaunchWindowAction, decide_launch_window_action};
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            IsIconic, IsWindowVisible, IsZoomed, SW_RESTORE, SW_SHOWMAXIMIZED, SW_SHOWNORMAL,
            SetForegroundWindow, ShowWindow,
        };
        // SAFETY: `hwnd` is the live GPUI top-level window handle created by `open_window`.
        unsafe {
            let handle = HWND(hwnd as _);
            match decide_launch_window_action(
                IsIconic(handle).as_bool(),
                IsWindowVisible(handle).as_bool(),
            ) {
                LaunchWindowAction::RestoreFromMinimized => {
                    let cmd = if want_maximized {
                        SW_SHOWMAXIMIZED
                    } else {
                        SW_RESTORE
                    };
                    let _ = ShowWindow(handle, cmd);
                }
                LaunchWindowAction::ShowNormal => {
                    let cmd = if want_maximized {
                        SW_SHOWMAXIMIZED
                    } else {
                        SW_SHOWNORMAL
                    };
                    let _ = ShowWindow(handle, cmd);
                }
                LaunchWindowAction::KeepVisible => {
                    if want_maximized && !IsZoomed(handle).as_bool() {
                        let _ = ShowWindow(handle, SW_SHOWMAXIMIZED);
                    }
                }
            }
            let _ = SetForegroundWindow(handle);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (hwnd, want_maximized);
    }
}

#[cfg(windows)]
impl WindowsTrayInner {
    fn post(&self, message: u32, value: usize) {
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
        let raw = self.tray_hwnd.load(Ordering::Acquire);
        if raw != 0 {
            // SAFETY: `raw` is the live hidden tray HWND owned by this instance.
            unsafe {
                let _ = PostMessageW(Some(HWND(raw as _)), message, WPARAM(value), LPARAM(0));
            }
        }
    }

    fn shutdown_inner(&self) {
        self.post(win_impl::WM_SAGE_SHUTDOWN, 0);
        self.tray_hwnd.store(0, Ordering::Release);
        let handle = self
            .thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(join) = handle
            && join.thread().id() != std::thread::current().id()
        {
            let _ = join.join();
        }
    }
}

#[cfg(windows)]
fn start_windows_tray(
    profile_dir: &Path,
    main_hwnd: isize,
    initial_active_turns: usize,
    tx: mpsc::Sender<TrayCommand>,
) -> SystemTray {
    let title = super::single_instance::tray_window_title(profile_dir);
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<isize>(1);
    let notice = Arc::new(Mutex::new(String::new()));
    let shown_notice = Arc::clone(&notice);
    let join = std::thread::Builder::new()
        .name("sage-win-tray".into())
        .spawn(move || {
            win_impl::run_tray_thread(
                title,
                main_hwnd,
                initial_active_turns,
                shown_notice,
                tx,
                ready_tx,
            );
        })
        .ok();
    let tray_hwnd = ready_rx
        .recv_timeout(std::time::Duration::from_millis(500))
        .unwrap_or(0);
    SystemTray {
        inner: Arc::new(WindowsTrayInner {
            tray_hwnd: AtomicIsize::new(tray_hwnd),
            notice,
            thread: Mutex::new(join),
        }),
    }
}
