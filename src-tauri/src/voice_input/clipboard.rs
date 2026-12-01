//! Non-concealed plain UTF-8 clipboard fallback for voice dictation zero-loss recovery.
//! Unlike saved-password copy, dictated transcripts remain visible in OS clipboard
//! history and are never auto-cleared so the user can immediately press Ctrl/Cmd+V.

use tauri::AppHandle;

pub const MAX_CLIPBOARD_FALLBACK_BYTES: usize = 32 * 1024;

pub(crate) fn write_plain_text(app: &AppHandle, text: &str) -> Result<(), String> {
    if text.is_empty() {
        return Ok(());
    }
    if text.len() > MAX_CLIPBOARD_FALLBACK_BYTES {
        return Err("Transcript exceeds clipboard fallback limit.".into());
    }
    write_platform(app, text.to_owned())
}

#[cfg(windows)]
fn write_platform(app: &AppHandle, text: String) -> Result<(), String> {
    use std::{iter, ptr, sync::mpsc};
    use tauri::Manager;
    use windows::Win32::{
        Foundation::{GlobalFree, HANDLE},
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            Ole::CF_UNICODETEXT,
        },
    };

    let Some(window) = app.get_webview_window("main") else {
        return Err("Main window is unavailable for clipboard write.".into());
    };
    let (tx, rx) = mpsc::sync_channel::<Result<(), String>>(1);
    let win = window.clone();
    window
        .run_on_main_thread(move || {
            let res = (|| -> Result<(), String> {
                let hwnd = win
                    .hwnd()
                    .map_err(|_| "Main window handle unavailable.".to_owned())?;
                // SAFETY: `hwnd` belongs to the live main window on its UI thread.
                unsafe { OpenClipboard(Some(hwnd)) }
                    .map_err(|err| format!("OpenClipboard failed: {err}"))?;
                let write_res = (|| -> Result<(), String> {
                    // SAFETY: clipboard is open on this thread.
                    unsafe { EmptyClipboard() }
                        .map_err(|err| format!("EmptyClipboard failed: {err}"))?;
                    let wide: Vec<u16> = text.encode_utf16().chain(iter::once(0)).collect();
                    let byte_len = wide.len() * std::mem::size_of::<u16>();
                    // SAFETY: allocate moveable global memory and copy UTF-16LE NUL-terminated text.
                    unsafe {
                        let mem = GlobalAlloc(GMEM_MOVEABLE, byte_len)
                            .map_err(|err| format!("GlobalAlloc failed: {err}"))?;
                        let dst = GlobalLock(mem).cast::<u8>();
                        if dst.is_null() {
                            let _ = GlobalFree(Some(mem));
                            return Err("GlobalLock returned null.".into());
                        }
                        ptr::copy_nonoverlapping(wide.as_ptr().cast::<u8>(), dst, byte_len);
                        let _ = GlobalUnlock(mem);
                        if let Err(err) =
                            SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(mem.0)))
                        {
                            let _ = GlobalFree(Some(mem));
                            return Err(format!("SetClipboardData failed: {err}"));
                        }
                    }
                    Ok(())
                })();
                // SAFETY: clipboard was opened above on this thread.
                let _ = unsafe { CloseClipboard() };
                write_res
            })();
            let _ = tx.send(res);
        })
        .map_err(|_| "Could not dispatch clipboard write to main thread.".to_owned())?;
    rx.recv()
        .map_err(|_| "Clipboard write did not complete.".to_owned())?
}

#[cfg(target_os = "macos")]
fn write_platform(app: &AppHandle, text: String) -> Result<(), String> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
    use objc2_foundation::NSString;
    use std::sync::mpsc;
    use tauri::Manager;

    let Some(window) = app.get_webview_window("main") else {
        return Err("Main window is unavailable for clipboard write.".into());
    };
    let (tx, rx) = mpsc::sync_channel::<Result<(), String>>(1);
    window
        .run_on_main_thread(move || {
            let pb = NSPasteboard::generalPasteboard();
            pb.clearContents();
            let ns = NSString::from_str(&text);
            let ok = unsafe { pb.setString_forType(&ns, NSPasteboardTypeString) };
            let _ = tx.send(if ok {
                Ok(())
            } else {
                Err("NSPasteboard write failed.".into())
            });
        })
        .map_err(|_| "Could not dispatch clipboard write to main thread.".to_owned())?;
    rx.recv()
        .map_err(|_| "Clipboard write did not complete.".to_owned())?
}

#[cfg(target_os = "linux")]
fn write_platform(app: &AppHandle, text: String) -> Result<(), String> {
    use std::sync::mpsc;
    use tauri::Manager;

    let Some(window) = app.get_webview_window("main") else {
        return Err("Main window is unavailable for clipboard write.".into());
    };
    let (tx, rx) = mpsc::sync_channel::<Result<(), String>>(1);
    window
        .run_on_main_thread(move || {
            let clipboard = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
            clipboard.set_text(&text);
            clipboard.store();
            let _ = tx.send(Ok(()));
        })
        .map_err(|_| "Could not dispatch clipboard write to main thread.".to_owned())?;
    rx.recv()
        .map_err(|_| "Clipboard write did not complete.".to_owned())?
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn write_platform(_app: &AppHandle, _text: String) -> Result<(), String> {
    Err("Clipboard fallback is unsupported on this platform.".into())
}
