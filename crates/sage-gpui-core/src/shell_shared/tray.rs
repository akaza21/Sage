//! Windows System Tray background residency (`Shell_NotifyIconW`) + hidden top-level
//! control window receiving left/right tray clicks and single-instance control messages.
//! Runs a per-profile Unix control socket on macOS and Linux for activation and replacement.

use std::path::Path;
use std::sync::Arc;
#[cfg(windows)]
use std::sync::Mutex;
#[cfg(windows)]
use std::sync::atomic::{AtomicIsize, Ordering};
#[cfg(windows)]
use std::thread::JoinHandle;

use gpui::Global;
use tokio::sync::mpsc;

#[path = "tray/native_window.rs"]
mod native_window;
#[cfg(unix)]
#[path = "tray_unix.rs"]
mod unix_impl;
#[cfg(windows)]
#[path = "tray_win32.rs"]
mod win_impl;

pub use native_window::extract_window_hwnd;
pub(crate) use native_window::{
    ensure_native_window_visible_on_launch, hide_native_window, hide_native_window_at_once,
    is_native_window_minimized, restore_native_window,
};

/// Commands emitted by the native system tray thread back into GPUI's foreground executor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    RestoreWindow,
    OpenNotifiedChat,
    RequestQuit,
    RequestReplace,
}

/// GPUI global wrapper exposing the running `SystemTray` handle to shell views & modals.
pub struct TrayController(pub SystemTray);

impl Global for TrayController {}

/// Cloneable handle to the background Windows system tray icon and control message loop.
#[derive(Clone)]
pub struct SystemTray {
    #[cfg(windows)]
    inner: Arc<WindowsTrayInner>,
    #[cfg(unix)]
    inner: Arc<unix_impl::UnixControlInner>,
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
        owns_profile_lock: bool,
        tx: mpsc::Sender<TrayCommand>,
    ) -> Self {
        #[cfg(windows)]
        {
            let _ = owns_profile_lock;
            start_windows_tray(profile_dir, main_hwnd, initial_active_turns, tx)
        }
        #[cfg(unix)]
        {
            let _ = (main_hwnd, initial_active_turns);
            Self {
                inner: Arc::new(unix_impl::UnixControlInner::start(
                    profile_dir,
                    owns_profile_lock,
                    tx,
                )),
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
            let mut shown = sage_core::sync::lock(&self.inner.notice);
            notice.clone_into(&mut shown);
            self.inner.post(win_impl::WM_SAGE_NOTIFY, 0);
        }
        #[cfg(not(windows))]
        let _ = notice;
    }

    /// Removes the tray icon (`NIM_DELETE`) and exits the tray message-pump thread cleanly.
    pub fn shutdown(&self) {
        #[cfg(any(windows, unix))]
        {
            self.inner.shutdown_inner();
        }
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
        let handle = sage_core::sync::lock(&self.thread).take();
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
