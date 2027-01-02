//! Unified native file open/save dialog helpers with real window HWND ownership on Windows,
//! shared COM STA lifetime & filter/folder plumbing, extension enforcement, and
//! `ScopedNativeDialogGuard` so window-blur handlers ignore Sage's own modal dialogs (`V5`, `T3`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use gpui::{App, Context, PathPromptOptions, SharedString, Window};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileFilter {
    pub label: &'static str,
    pub pattern: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SaveFileFilter {
    pub description: &'static str,
    pub pattern: &'static str,
    pub default_ext: &'static str,
}

pub const PNG_SAVE_FILTER: SaveFileFilter = SaveFileFilter {
    description: "PNG image (*.png)",
    pattern: "*.png",
    default_ext: "png",
};

pub const SVG_SAVE_FILTER: SaveFileFilter = SaveFileFilter {
    description: "SVG image (*.svg)",
    pattern: "*.svg",
    default_ext: "svg",
};

pub const ALL_FILES_SAVE_FILTER: SaveFileFilter = SaveFileFilter {
    description: "All files (*.*)",
    pattern: "*.*",
    default_ext: "",
};

static ACTIVE_NATIVE_DIALOGS: AtomicUsize = AtomicUsize::new(0);

/// RAII guard tracking an open Sage-owned native OS dialog so window-activation blur ignores
/// focus loss caused by our own modal file picker (`T3`).
#[derive(Debug)]
pub struct ScopedNativeDialogGuard(());

impl Drop for ScopedNativeDialogGuard {
    fn drop(&mut self) {
        let _ = ACTIVE_NATIVE_DIALOGS.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            Some(n.saturating_sub(1))
        });
    }
}

pub fn acquire_native_dialog_guard() -> ScopedNativeDialogGuard {
    ACTIVE_NATIVE_DIALOGS.fetch_add(1, Ordering::AcqRel);
    ScopedNativeDialogGuard(())
}

pub fn active_native_dialog_count() -> usize {
    ACTIVE_NATIVE_DIALOGS.load(Ordering::Acquire)
}

/// Appends `default_ext` when the chosen path has no extension (or a bare trailing dot).
pub fn ensure_save_extension(path: PathBuf, default_ext: &str) -> PathBuf {
    let ext = default_ext.trim_start_matches('.');
    if ext.is_empty() || path.extension().is_some_and(|e| !e.is_empty()) {
        return path;
    }
    let raw = path.to_string_lossy();
    let trimmed = raw.trim_end_matches('.');
    PathBuf::from(format!("{trimmed}.{ext}"))
}

#[cfg(windows)]
pub(crate) fn extract_win32_hwnd(window: &Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

#[cfg(not(windows))]
pub fn extract_win32_hwnd(_window: &Window) -> Option<isize> {
    None
}

pub fn ask_for_path(
    is_folder: bool,
    title: SharedString,
    cx: &App,
) -> impl Future<Output = sage_core::error::AppResult<Option<PathBuf>>> + use<> {
    let answer = ask_for_paths(is_folder, false, title, cx);
    async move {
        Ok(answer
            .await
            .map_err(sage_core::error::AppError::InvalidRequest)?
            .into_iter()
            .next())
    }
}

pub(crate) fn ask_for_paths(
    is_folder: bool,
    multiple: bool,
    title: SharedString,
    cx: &App,
) -> impl Future<Output = Result<Vec<PathBuf>, String>> + use<> {
    let guard = acquire_native_dialog_guard();
    let answer = cx.prompt_for_paths(PathPromptOptions {
        files: !is_folder,
        directories: is_folder,
        multiple,
        prompt: Some(title),
    });
    async move {
        let _guard = guard;
        let Ok(answer) = answer.await else {
            return Ok(Vec::new());
        };
        let paths = answer.map_err(|error| error.to_string())?;
        Ok(paths.unwrap_or_default())
    }
}

/// Opens a native single-file open picker centered over `window`, honoring `initial_dir` and
/// `filters` while holding a `ScopedNativeDialogGuard`.
pub fn pick_single_file<V: 'static>(
    window: &Window,
    title: impl Into<String>,
    initial_dir: Option<PathBuf>,
    filters: Vec<FileFilter>,
    on_picked: impl FnOnce(PathBuf, &mut gpui::App) + 'static,
    cx: &mut Context<V>,
) {
    let title = title.into();
    #[cfg(windows)]
    {
        let owner_hwnd = extract_win32_hwnd(window);
        cx.spawn(async move |_, cx| {
            let _guard = acquire_native_dialog_guard();
            let picked = cx
                .background_executor()
                .spawn(async move {
                    windows_com::run_file_open(owner_hwnd, &title, initial_dir.as_deref(), &filters)
                })
                .await;
            if let Some(path) = picked {
                cx.update(|cx| on_picked(path, cx));
            }
        })
        .detach();
    }
    #[cfg(not(windows))]
    {
        let _ = (window, initial_dir, filters);
        let picked = ask_for_path(false, title.into(), cx);
        cx.spawn(async move |_, cx| {
            if let Ok(Some(path)) = picked.await {
                cx.update(|cx| on_picked(path, cx));
            }
        })
        .detach();
    }
}

/// Prompts for a save destination with `filter` and real `owner_hwnd` (captured from the calling
/// `Window`), keeping `ScopedNativeDialogGuard` alive until the dialog completes.
pub async fn prompt_save_path_with_filter(
    owner_hwnd: Option<isize>,
    dir: PathBuf,
    suggested_name: String,
    filter: SaveFileFilter,
    cx: &gpui::AsyncApp,
) -> Option<PathBuf> {
    let _dialog_guard = acquire_native_dialog_guard();
    let chosen = prompt_platform_save(owner_hwnd, dir, suggested_name, filter, cx).await;
    chosen.map(|path| ensure_save_extension(path, filter.default_ext))
}

async fn prompt_platform_save(
    owner_hwnd: Option<isize>,
    dir: PathBuf,
    suggested_name: String,
    filter: SaveFileFilter,
    cx: &gpui::AsyncApp,
) -> Option<PathBuf> {
    #[cfg(windows)]
    if owner_hwnd.is_some() {
        return cx
            .background_executor()
            .spawn(async move {
                windows_com::run_file_save(owner_hwnd, &dir, &suggested_name, filter)
            })
            .await;
    }
    #[cfg(not(windows))]
    let _ = (owner_hwnd, filter);
    let rx = cx.update(|cx: &mut gpui::App| cx.prompt_for_new_path(&dir, Some(&suggested_name)));
    rx.await.ok()?.ok()?
}

#[cfg(windows)]
mod windows_com {
    use std::ffi::c_void;
    use std::path::{Path, PathBuf};

    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        CoUninitialize,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FileOpenDialog, FileSaveDialog, IFileDialog,
        IFileOpenDialog, IFileSaveDialog, IShellItem, SHCreateItemFromParsingName,
        SIGDN_FILESYSPATH,
    };
    use windows::core::{HSTRING, PCWSTR};

    use super::{FileFilter, SaveFileFilter};

    struct ComStaGuard(bool);
    impl Drop for ComStaGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: Paired with a succeeded `CoInitializeEx` on this same worker thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    fn init_com_sta() -> ComStaGuard {
        // SAFETY: Dedicated worker thread COM STA initialization paired with `ComStaGuard::drop`.
        ComStaGuard(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }

    fn apply_folder_and_filters(dialog: &IFileDialog, dir: Option<&Path>, filters: &[FileFilter]) {
        if let Some(dir) = dir.filter(|p| !p.as_os_str().is_empty() && p.is_dir()) {
            let resolved = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
            let raw = resolved.display().to_string();
            let trimmed = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
            let hfolder = HSTRING::from(trimmed);
            // SAFETY: `hfolder` is a valid null-terminated UTF-16 string for this COM call.
            let item = unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(&hfolder, None) };
            if let Ok(item) = item {
                // SAFETY: `item` is a valid `IShellItem` COM interface returned by Shell32.
                let _ = unsafe { dialog.SetFolder(&item) };
            }
        }
        let hstrings: Vec<(HSTRING, HSTRING)> = filters
            .iter()
            .map(|f| (HSTRING::from(f.label), HSTRING::from(f.pattern)))
            .collect();
        if !hstrings.is_empty() {
            let specs: Vec<COMDLG_FILTERSPEC> = hstrings
                .iter()
                .map(|(name, spec)| COMDLG_FILTERSPEC {
                    pszName: PCWSTR::from_raw(name.as_ptr()),
                    pszSpec: PCWSTR::from_raw(spec.as_ptr()),
                })
                .collect();
            // SAFETY: `hstrings` backing buffers outlive the `SetFileTypes` call.
            let _ = unsafe { dialog.SetFileTypes(&specs) };
        }
    }

    fn show_and_read_path(dialog: &IFileDialog, owner_hwnd: Option<isize>) -> Option<PathBuf> {
        let owner = owner_hwnd
            .filter(|&raw| raw != 0)
            .map(|raw| HWND(raw as *mut c_void));
        // SAFETY: `owner` is either `None` or the caller's live Win32 `HWND`; `GetDisplayName`
        // allocates with `CoTaskMemAlloc` and is freed with `CoTaskMemFree` immediately after copy.
        unsafe {
            dialog.Show(owner).ok()?;
            let item = dialog.GetResult().ok()?;
            let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let s = pwstr.to_string().ok();
            CoTaskMemFree(Some(pwstr.as_ptr() as *const c_void));
            s.map(PathBuf::from)
        }
    }

    pub(super) fn run_file_open(
        owner_hwnd: Option<isize>,
        title: &str,
        initial_dir: Option<&Path>,
        filters: &[FileFilter],
    ) -> Option<PathBuf> {
        let _com = init_com_sta();
        // SAFETY: Creating standard Win32 Shell `FileOpenDialog` COM coclass on an STA thread.
        let dialog: IFileOpenDialog =
            unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL) }.ok()?;
        let base: IFileDialog = windows::core::Interface::cast(&dialog).ok()?;
        let title_h = HSTRING::from(title);
        // SAFETY: `title_h` outlives `SetTitle`; options are standard Win32 dialog flags.
        unsafe {
            if let Ok(opts) = base.GetOptions() {
                let _ = base.SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST);
            }
            let _ = base.SetTitle(&title_h);
        }
        apply_folder_and_filters(&base, initial_dir, filters);
        show_and_read_path(&base, owner_hwnd)
    }

    pub(super) fn run_file_save(
        owner_hwnd: Option<isize>,
        dir: &Path,
        suggested_name: &str,
        filter: SaveFileFilter,
    ) -> Option<PathBuf> {
        let _com = init_com_sta();
        // SAFETY: Creating standard Win32 Shell `FileSaveDialog` COM coclass on an STA thread.
        let dialog: IFileSaveDialog =
            unsafe { CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL) }.ok()?;
        let base: IFileDialog = windows::core::Interface::cast(&dialog).ok()?;
        let filters = if filter.pattern == "*.*" {
            vec![FileFilter {
                label: filter.description,
                pattern: filter.pattern,
            }]
        } else {
            vec![
                FileFilter {
                    label: filter.description,
                    pattern: filter.pattern,
                },
                FileFilter {
                    label: "All files (*.*)",
                    pattern: "*.*",
                },
            ]
        };
        apply_folder_and_filters(&base, Some(dir), &filters);
        let name_h = HSTRING::from(suggested_name);
        let ext_h = HSTRING::from(filter.default_ext);
        // SAFETY: `name_h` and `ext_h` outlive the `SetFileTypeIndex`/`SetDefaultExtension`/`SetFileName` calls.
        unsafe {
            let _ = base.SetFileTypeIndex(1);
            if !filter.default_ext.is_empty() {
                let _ = base.SetDefaultExtension(&ext_h);
            }
            let _ = base.SetFileName(&name_h);
        }
        show_and_read_path(&base, owner_hwnd)
    }
}
