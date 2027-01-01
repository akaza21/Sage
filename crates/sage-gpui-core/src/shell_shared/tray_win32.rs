//! Dedicated Win32 hidden control window and `Shell_NotifyIconW` message loop for `tray.rs`.

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc;
use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_USER, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NIN_BALLOONUSERCLICK, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CREATESTRUCTW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetCursorPos, GetMessageW,
    GetSystemMetrics, GetWindowLongPtrW, HICON, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR,
    LoadIconW, LoadImageW, MF_DISABLED, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, PostMessageW,
    PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SM_CXSMICON, SM_CYSMICON,
    SetForegroundWindow, SetMenuDefaultItem, SetWindowLongPtrW, TPM_BOTTOMALIGN, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_APP, WM_CONTEXTMENU,
    WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NCCREATE, WM_NCDESTROY, WM_NULL, WM_RBUTTONUP, WNDCLASSEXW,
    WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::PCWSTR;

use super::{TrayCommand, restore_native_window};
use crate::shell_shared::close_guard::{tray_status_menu_label, tray_tooltip_text};
use crate::shell_shared::single_instance::{
    TRAY_WINDOW_CLASS, WM_SAGE_ACTIVATE, WM_SAGE_REPLACE, to_wide_null,
};

const WM_SAGE_TRAY: u32 = WM_APP + 1;
pub(super) const WM_SAGE_UPDATE_STATUS: u32 = WM_APP + 3;
pub(super) const WM_SAGE_SHUTDOWN: u32 = WM_APP + 4;
pub(super) const WM_SAGE_NOTIFY: u32 = WM_APP + 5;
const TRAY_ICON_UID: u32 = 1;
const IDM_OPEN: usize = 1001;
const IDM_STATUS: usize = 1002;
const IDM_QUIT: usize = 1003;

struct TrayWindowState {
    main_hwnd: isize,
    active_turns: usize,
    notice: Arc<Mutex<String>>,
    tx: mpsc::Sender<TrayCommand>,
    icon: HICON,
    owns_icon: bool,
    icon_added: bool,
    taskbar_created_msg: u32,
}

impl Drop for TrayWindowState {
    fn drop(&mut self) {
        if self.owns_icon && !self.icon.is_invalid() {
            // SAFETY: `self.icon` was loaded exclusively via `LoadImageW` without `LR_SHARED`.
            unsafe {
                let _ = DestroyIcon(self.icon);
            }
        }
    }
}

pub(super) fn run_tray_thread(
    window_title: String,
    main_hwnd: isize,
    initial_active_turns: usize,
    notice: Arc<Mutex<String>>,
    tx: mpsc::Sender<TrayCommand>,
    ready_tx: SyncSender<isize>,
) {
    // SAFETY: `GetModuleHandleW(None)` returns the current executable's module handle.
    let Ok(module) = (unsafe { GetModuleHandleW(None) }) else {
        let _ = ready_tx.send(0);
        return;
    };
    let hinstance: HINSTANCE = module.into();
    let class_wide = to_wide_null(TRAY_WINDOW_CLASS);
    let title_wide = to_wide_null(&window_title);

    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(tray_wnd_proc),
        hInstance: hinstance,
        lpszClassName: PCWSTR(class_wide.as_ptr()),
        ..Default::default()
    };
    // SAFETY: `wc` is properly initialized and `class_wide` lives through registration.
    let atom = unsafe { RegisterClassExW(&wc) };
    if atom == 0 {
        // SAFETY: Reads the thread-local error set by `RegisterClassExW`.
        let err = unsafe { GetLastError() };
        if err != ERROR_CLASS_ALREADY_EXISTS {
            let _ = ready_tx.send(0);
            return;
        }
    }

    let (icon, owns_icon) = load_sage_tray_icon(hinstance);
    let taskbar_msg_name = to_wide_null("TaskbarCreated");
    // SAFETY: `taskbar_msg_name` is a valid NUL-terminated UTF-16 string.
    let taskbar_created_msg = unsafe { RegisterWindowMessageW(PCWSTR(taskbar_msg_name.as_ptr())) };

    let state = Box::new(TrayWindowState {
        main_hwnd,
        active_turns: initial_active_turns,
        notice,
        tx,
        icon,
        owns_icon,
        icon_added: false,
        taskbar_created_msg,
    });
    let state_ptr = Box::into_raw(state);

    // Hidden top-level tool window (NOT HWND_MESSAGE) so both `FindWindowW` (single-instance
    // activation) and `TaskbarCreated` Explorer-restart broadcasts reach it.
    // SAFETY: Class & title are valid UTF-16; `state_ptr` transfers to `WM_NCCREATE`/`WM_NCDESTROY`.
    let created = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            PCWSTR(class_wide.as_ptr()),
            PCWSTR(title_wide.as_ptr()),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            Some(state_ptr as *const c_void),
        )
    };
    let Ok(hwnd) = created else {
        // SAFETY: Window creation failed before `WM_NCDESTROY` took ownership.
        unsafe { drop(Box::from_raw(state_ptr)) };
        let _ = ready_tx.send(0);
        return;
    };

    // SAFETY: `hwnd` was created on this thread and holds `state_ptr` in `GWLP_USERDATA`.
    unsafe {
        if let Some(st) = state_mut(hwnd) {
            add_tray_icon(hwnd, st);
        }
    }
    let _ = ready_tx.send(hwnd.0 as isize);

    let mut msg = MSG::default();
    // SAFETY: Standard Win32 message loop running on the dedicated tray thread.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn load_sage_tray_icon(hinstance: HINSTANCE) -> (HICON, bool) {
    // SAFETY: Reads standard small-icon system metrics.
    let (cx, cy) = unsafe { (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON)) };
    // `assets/icons/sage.rc` embeds `1 ICON "icon.ico"` (`IDI_ICON1 = 1`).
    // SAFETY: Integer resource ID `1` passed via `MAKEINTRESOURCEW`-equivalent pointer.
    if let Ok(handle) = unsafe {
        LoadImageW(
            Some(hinstance),
            PCWSTR(std::ptr::without_provenance(1)),
            IMAGE_ICON,
            cx.max(16),
            cy.max(16),
            LR_DEFAULTCOLOR,
        )
    } && !handle.is_invalid()
    {
        return (HICON(handle.0), true);
    }
    // SAFETY: System stock icon fallback; shared handle must not be destroyed.
    let fallback = unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default();
    (fallback, false)
}

fn build_nid(hwnd: HWND, st: &TrayWindowState) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_UID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_SAGE_TRAY,
        hIcon: st.icon,
        ..Default::default()
    };
    copy_text(&mut nid.szTip, &tray_tooltip_text(st.active_turns));
    nid
}

fn copy_text(field: &mut [u16], text: &str) {
    let room = field.len() - 1;
    for (dst, ch) in field[..room].iter_mut().zip(text.encode_utf16()) {
        *dst = ch;
    }
}

unsafe fn add_tray_icon(hwnd: HWND, st: &mut TrayWindowState) {
    let nid = build_nid(hwnd, st);
    // SAFETY: `nid` has valid `cbSize`, live `hwnd`, and NUL-terminated `szTip`.
    st.icon_added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool();
}

unsafe fn update_tray_tooltip(hwnd: HWND, st: &TrayWindowState) {
    if !st.icon_added {
        return;
    }
    let nid = build_nid(hwnd, st);
    // SAFETY: `nid` matches the existing tray icon registration.
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

unsafe fn show_notice(hwnd: HWND, st: &TrayWindowState) {
    if !st.icon_added {
        return;
    }
    let mut nid = build_nid(hwnd, st);
    nid.uFlags |= NIF_INFO;
    nid.dwInfoFlags = NIIF_USER;
    copy_text(&mut nid.szInfoTitle, "Sage");
    let notice = st.notice.lock();
    let notice = notice.unwrap_or_else(std::sync::PoisonError::into_inner);
    copy_text(&mut nid.szInfo, &notice);
    drop(notice);
    // SAFETY: `nid` matches the existing tray icon and its text fields are NUL-terminated.
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

unsafe fn delete_tray_icon(hwnd: HWND, st: &mut TrayWindowState) {
    if !st.icon_added {
        return;
    }
    let nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_UID,
        ..Default::default()
    };
    // SAFETY: Removes the tray icon registered for `(hwnd, TRAY_ICON_UID)`.
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
    st.icon_added = false;
}

unsafe fn show_context_menu(hwnd: HWND, st: &TrayWindowState) {
    // SAFETY: Creates a transient popup menu destroyed unconditionally before return.
    let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
        return;
    };
    let open_text = to_wide_null("Open Sage");
    let status_text = to_wide_null(&tray_status_menu_label(st.active_turns));
    let quit_text = to_wide_null("Quit Sage");
    let mut pt = POINT::default();
    // SAFETY: All menu strings are NUL-terminated UTF-16 and `menu` is valid.
    let chosen = unsafe {
        let _ = AppendMenuW(menu, MF_STRING, IDM_OPEN, PCWSTR(open_text.as_ptr()));
        let _ = SetMenuDefaultItem(menu, IDM_OPEN as u32, 0);
        let _ = AppendMenuW(
            menu,
            MF_STRING | MF_GRAYED | MF_DISABLED,
            IDM_STATUS,
            PCWSTR(status_text.as_ptr()),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, IDM_QUIT, PCWSTR(quit_text.as_ptr()));
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_NONOTIFY,
            pt.x,
            pt.y,
            None,
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        cmd.0 as usize
    };
    if chosen == IDM_OPEN {
        restore_native_window(st.main_hwnd);
        let _ = st.tx.try_send(TrayCommand::RestoreWindow);
    } else if chosen == IDM_QUIT {
        let _ = st.tx.try_send(TrayCommand::RequestQuit);
    }
}

unsafe fn state_mut<'a>(hwnd: HWND) -> Option<&'a mut TrayWindowState> {
    // SAFETY: Reads the `TrayWindowState` pointer stored during `WM_NCCREATE`.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut TrayWindowState;
    // SAFETY: Non-null pointer remains valid on the tray thread until `WM_NCDESTROY`.
    unsafe { ptr.as_mut() }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = lparam.0 as *const CREATESTRUCTW;
        if !cs.is_null() {
            // SAFETY: `lpCreateParams` is our `Box::into_raw(TrayWindowState)` from `CreateWindowExW`.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*cs).lpCreateParams as isize);
            }
        }
        // SAFETY: Delegates standard non-client creation to Win32 default handler.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    if msg == WM_NCDESTROY {
        // SAFETY: Clears user data pointer and reclaims the boxed `TrayWindowState` once.
        let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut TrayWindowState;
        if !ptr.is_null() {
            // SAFETY: `ptr` was allocated via `Box::into_raw` and has never been freed.
            unsafe {
                let mut st = Box::from_raw(ptr);
                delete_tray_icon(hwnd, &mut st);
            }
        }
        // SAFETY: Delegates standard non-client destruction to Win32 default handler.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    // SAFETY: Runs exclusively on the tray thread between `WM_NCCREATE` and `WM_NCDESTROY`.
    if let Some(st) = unsafe { state_mut(hwnd) } {
        if st.taskbar_created_msg != 0 && msg == st.taskbar_created_msg {
            // SAFETY: Re-registers tray icon if Windows Explorer restarts.
            unsafe { add_tray_icon(hwnd, st) };
            return LRESULT(0);
        }
        match msg {
            WM_SAGE_TRAY => {
                let event = (lparam.0 as u32) & 0xFFFF;
                if event == WM_LBUTTONUP || event == WM_LBUTTONDBLCLK {
                    restore_native_window(st.main_hwnd);
                    let _ = st.tx.try_send(TrayCommand::RestoreWindow);
                } else if event == NIN_BALLOONUSERCLICK {
                    restore_native_window(st.main_hwnd);
                    let _ = st.tx.try_send(TrayCommand::OpenNotifiedChat);
                } else if event == WM_RBUTTONUP || event == WM_CONTEXTMENU {
                    // SAFETY: Displays and cleans up native context menu on the tray thread.
                    unsafe { show_context_menu(hwnd, st) };
                }
                return LRESULT(0);
            }
            WM_SAGE_ACTIVATE => {
                restore_native_window(st.main_hwnd);
                let _ = st.tx.try_send(TrayCommand::RestoreWindow);
                return LRESULT(0);
            }
            WM_SAGE_REPLACE => {
                let _ = st.tx.try_send(TrayCommand::RequestReplace);
                return LRESULT(0);
            }
            WM_SAGE_UPDATE_STATUS => {
                st.active_turns = wparam.0;
                // SAFETY: Updates registered tray tooltip text.
                unsafe { update_tray_tooltip(hwnd, st) };
                return LRESULT(0);
            }
            WM_SAGE_NOTIFY => {
                // SAFETY: Shows the text on the registered tray icon.
                unsafe { show_notice(hwnd, st) };
                return LRESULT(0);
            }
            WM_SAGE_SHUTDOWN => {
                // SAFETY: Deletes tray icon, destroys hidden window, and exits thread loop.
                unsafe {
                    delete_tray_icon(hwnd, st);
                    let _ = DestroyWindow(hwnd);
                    PostQuitMessage(0);
                }
                return LRESULT(0);
            }
            _ => {}
        }
    }
    // SAFETY: Standard Win32 fallback window procedure.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
