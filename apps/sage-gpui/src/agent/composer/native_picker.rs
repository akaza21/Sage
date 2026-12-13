//! Native file picker dialog (centered on parent window, optional initial directory & extension
//! filters) and bounded original-filename registry for user-attached images.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use base64::Engine as _;
use gpui::{Context, Window};

const MAX_REMEMBERED_IMAGE_NAMES: usize = 128;

fn image_name_registry() -> &'static Mutex<VecDeque<(u64, String)>> {
    static REGISTRY: OnceLock<Mutex<VecDeque<(u64, String)>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Records the original filename for a user-attached image so sent message bubbles display it
/// instead of a synthetic `"image-1.jpeg"` fallback.
pub(in crate::agent) fn remember_attached_image_name(bytes: &[u8], label: &str) {
    let clean = label.trim();
    if bytes.is_empty() || clean.is_empty() {
        return;
    }
    let key = fnv1a_64(bytes);
    let Ok(mut guard) = image_name_registry().lock() else {
        return;
    };
    if let Some(pos) = guard.iter().position(|(k, _)| *k == key) {
        guard.remove(pos);
    }
    if guard.len() >= MAX_REMEMBERED_IMAGE_NAMES {
        guard.pop_front();
    }
    guard.push_back((key, clean.to_owned()));
}

/// Looks up a previously remembered filename for raw image bytes.
pub(in crate::agent) fn lookup_attached_image_name(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let key = fnv1a_64(bytes);
    let guard = image_name_registry().lock().ok()?;
    guard
        .iter()
        .rev()
        .find(|(k, _)| *k == key)
        .map(|(_, name)| name.clone())
}

/// Looks up a previously remembered filename for a `data:image/...;base64,...` URL.
pub(in crate::agent) fn lookup_attached_image_name_for_data_url(data_url: &str) -> Option<String> {
    let (_, b64) = data_url.split_once(";base64,")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    lookup_attached_image_name(&bytes)
}

#[derive(Clone)]
pub(super) struct FileFilter {
    pub label: &'static str,
    pub pattern: &'static str,
}

/// Opens a native single-file picker dialog, honoring `initial_dir`, `filters`, and the live
/// window owner on Windows so the dialog opens centered over Sage in the active project folder.
pub(super) fn pick_single_file<V: 'static>(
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
            let picked = cx
                .background_executor()
                .spawn(async move {
                    run_windows_file_open_dialog(owner_hwnd, &title, initial_dir, &filters)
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
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(title.into()),
        });
        cx.spawn(async move |_, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(path) = paths.into_iter().next()
            {
                cx.update(|cx| on_picked(path, cx));
            }
        })
        .detach();
    }
}

#[cfg(windows)]
fn extract_win32_hwnd(window: &Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

#[cfg(windows)]
fn run_windows_file_open_dialog(
    owner_hwnd: Option<isize>,
    title: &str,
    initial_dir: Option<PathBuf>,
    filters: &[FileFilter],
) -> Option<PathBuf> {
    use std::ffi::c_void;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        CoUninitialize,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FileOpenDialog, IFileOpenDialog, IShellItem,
        SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
    };
    use windows::core::{HSTRING, PCWSTR};

    // SAFETY: Each call runs on a dedicated worker thread; COM apartment initialization and
    // uninitialization are strictly paired via the `com_init` guard below.
    let com_ok = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: Matches the succeeded `CoInitializeEx` on this thread.
                unsafe { CoUninitialize() };
            }
        }
    }
    let _guard = ComGuard(com_ok);

    // SAFETY: Standard Win32 Shell `FileOpenDialog` COM coclass.
    let dialog: IFileOpenDialog =
        unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL) }.ok()?;

    // SAFETY: Valid COM interface calls with Rust-owned HSTRING buffers kept alive through the call.
    unsafe {
        if let Ok(opts) = dialog.GetOptions() {
            let _ = dialog.SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST);
        }
        let title_h = HSTRING::from(title);
        let _ = dialog.SetTitle(&title_h);

        let filter_hstrings: Vec<(HSTRING, HSTRING)> = filters
            .iter()
            .map(|f| (HSTRING::from(f.label), HSTRING::from(f.pattern)))
            .collect();
        if !filter_hstrings.is_empty() {
            let specs: Vec<COMDLG_FILTERSPEC> = filter_hstrings
                .iter()
                .map(|(name, spec)| COMDLG_FILTERSPEC {
                    pszName: PCWSTR::from_raw(name.as_ptr()),
                    pszSpec: PCWSTR::from_raw(spec.as_ptr()),
                })
                .collect();
            let _ = dialog.SetFileTypes(&specs);
        }

        if let Some(dir) = initial_dir.filter(|p| p.is_dir()) {
            let dir_h = HSTRING::from(dir.as_os_str());
            if let Ok(folder_item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&dir_h, None) {
                let _ = dialog.SetFolder(&folder_item);
            }
        }

        let owner = owner_hwnd.map(|raw| HWND(raw as *mut c_void));
        if dialog.Show(owner).is_err() {
            return None;
        }
        let item = dialog.GetResult().ok()?;
        let display_ptr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = display_ptr.to_string().ok();
        CoTaskMemFree(Some(display_ptr.as_ptr() as *const c_void));
        path_str.map(PathBuf::from)
    }
}
