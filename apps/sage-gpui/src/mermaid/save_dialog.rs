//! Native save-file dialog helper with typed file-type filters, default extension enforcement,
//! and `ScopedNativeDialogGuard` protection so Lightbox blur ignores our own save dialog (`T3`).

use std::path::{Path, PathBuf};

#[cfg(not(windows))]
use gpui::App;

use crate::popover::acquire_native_dialog_guard;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SaveFileFilter {
    pub description: &'static str,
    pub pattern: &'static str,
    pub default_ext: &'static str,
}

pub(super) const PNG_SAVE_FILTER: SaveFileFilter = SaveFileFilter {
    description: "PNG image (*.png)",
    pattern: "*.png",
    default_ext: "png",
};

pub(super) const SVG_SAVE_FILTER: SaveFileFilter = SaveFileFilter {
    description: "SVG image (*.svg)",
    pattern: "*.svg",
    default_ext: "svg",
};

/// Appends `default_ext` when the chosen path has no extension (or a bare trailing dot).
pub fn ensure_save_extension(path: PathBuf, default_ext: &str) -> PathBuf {
    let ext = default_ext.trim_start_matches('.');
    if ext.is_empty() {
        return path;
    }
    if path.extension().is_some_and(|e| !e.is_empty()) {
        return path;
    }
    let raw = path.to_string_lossy();
    let trimmed = raw.trim_end_matches('.');
    PathBuf::from(format!("{trimmed}.{ext}"))
}

/// Prompts for a save path with `filter`, keeping a `ScopedNativeDialogGuard` alive until the
/// dialog completes so window-blur dismissal does not close the Lightbox behind the dialog.
pub(super) async fn prompt_save_path_with_filter(
    dir: PathBuf,
    suggested_name: String,
    filter: SaveFileFilter,
    cx: &gpui::AsyncApp,
) -> Option<PathBuf> {
    let _dialog_guard = acquire_native_dialog_guard();
    let chosen = prompt_platform_save_path(dir, suggested_name, filter, cx).await;
    chosen.map(|path| ensure_save_extension(path, filter.default_ext))
}

#[cfg(windows)]
async fn prompt_platform_save_path(
    dir: PathBuf,
    suggested_name: String,
    filter: SaveFileFilter,
    cx: &gpui::AsyncApp,
) -> Option<PathBuf> {
    cx.background_executor()
        .spawn(async move { windows_save_dialog(&dir, &suggested_name, filter) })
        .await
}

#[cfg(not(windows))]
async fn prompt_platform_save_path(
    dir: PathBuf,
    suggested_name: String,
    _filter: SaveFileFilter,
    cx: &gpui::AsyncApp,
) -> Option<PathBuf> {
    let rx = cx.update(|cx: &mut App| cx.prompt_for_new_path(&dir, Some(&suggested_name)));
    match rx.await {
        Ok(Ok(path)) => path,
        _ => None,
    }
}

#[cfg(windows)]
fn windows_save_dialog(
    dir: &Path,
    suggested_name: &str,
    filter: SaveFileFilter,
) -> Option<PathBuf> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        CoUninitialize,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FileSaveDialog, IFileSaveDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    use windows::core::{HSTRING, PCWSTR, w};

    struct ComStaGuard(bool);
    impl Drop for ComStaGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: Paired with a successful `CoInitializeEx` on this same worker thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    // SAFETY: Standard per-thread COM STA initialization before creating `FileSaveDialog`.
    let com_hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let _com_guard = ComStaGuard(com_hr.is_ok());

    // SAFETY: Creating the standard Windows Shell `FileSaveDialog` COM class on an STA thread.
    let dialog: IFileSaveDialog =
        unsafe { CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL) }.ok()?;

    if !dir.as_os_str().is_empty()
        && let Ok(canon) = std::fs::canonicalize(dir)
    {
        let raw = canon.display().to_string();
        let trimmed = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
        let hfolder = HSTRING::from(trimmed);
        // SAFETY: `hfolder` is a valid null-terminated UTF-16 string for the call duration.
        if let Ok(item) = unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(&hfolder, None) }
        {
            // SAFETY: `item` is a valid `IShellItem` COM interface returned by Shell32.
            let _ = unsafe { dialog.SetFolder(&item) };
        }
    }

    let name_h = HSTRING::from(suggested_name);
    let ext_h = HSTRING::from(filter.default_ext);
    let desc_w: Vec<u16> = filter
        .description
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let pat_w: Vec<u16> = filter
        .pattern
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let specs = [
        COMDLG_FILTERSPEC {
            pszName: PCWSTR(desc_w.as_ptr()),
            pszSpec: PCWSTR(pat_w.as_ptr()),
        },
        COMDLG_FILTERSPEC {
            pszName: w!("All files (*.*)"),
            pszSpec: w!("*.*"),
        },
    ];

    // SAFETY: `GetForegroundWindow` returns either a valid top-level HWND or null.
    let fg: HWND = unsafe { GetForegroundWindow() };
    let owner = (!fg.0.is_null()).then_some(fg);

    // SAFETY: `desc_w`, `pat_w`, `name_h`, and `ext_h` outlive `SetFileTypes`/`SetFileName`/`Show`.
    unsafe {
        let _ = dialog.SetFileTypes(&specs);
        let _ = dialog.SetFileTypeIndex(1);
        let _ = dialog.SetDefaultExtension(&ext_h);
        let _ = dialog.SetFileName(&name_h);
        dialog.Show(owner).ok()?;
    }

    // SAFETY: `Show` returned `S_OK`, so `GetResult` yields the chosen `IShellItem`.
    let item = unsafe { dialog.GetResult() }.ok()?;
    // SAFETY: `GetDisplayName` allocates with `CoTaskMemAlloc`; freed via `CoTaskMemFree` below.
    let path_str = unsafe {
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as _));
        s?
    };
    Some(PathBuf::from(path_str))
}
