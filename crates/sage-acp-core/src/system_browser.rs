use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserError {
    Unavailable,
    Failed,
}

pub fn open_https(url: &str) -> Result<(), BrowserError> {
    if url.chars().any(char::is_control) {
        return Err(BrowserError::Failed);
    }
    let parsed = url::Url::parse(url).map_err(|_| BrowserError::Failed)?;
    if parsed.scheme() != "https" || parsed.host_str().is_none_or(str::is_empty) {
        return Err(BrowserError::Failed);
    }
    open(parsed.as_str())
}

pub const fn available() -> bool {
    cfg!(any(windows, target_os = "macos", target_os = "linux"))
}

pub fn open_dev_bridge(url: &url::Url) -> Result<(), BrowserError> {
    if url.scheme() != "http" || url.host_str() != Some("127.0.0.1") {
        return Err(BrowserError::Failed);
    }
    open(url.as_str())
}

fn validate_local_path(path: &Path) -> Result<&str, BrowserError> {
    let raw = path.to_str().ok_or(BrowserError::Failed)?;
    if !path.is_absolute()
        || raw.is_empty()
        || raw.starts_with(r"\\")
        || raw.starts_with("//")
        || raw.contains('"')
        || raw.chars().any(char::is_control)
    {
        return Err(BrowserError::Failed);
    }
    Ok(raw)
}

/// Opens a caller-validated local file in the OS default handler (reviewed spawn boundary).
pub fn open_local_file(path: &Path) -> Result<(), BrowserError> {
    let raw = validate_local_path(path)?;
    open(raw)
}

/// Reveals a caller-validated local file or folder in the OS file manager (reviewed spawn boundary).
pub fn reveal_local_path(path: &Path) -> Result<(), BrowserError> {
    let raw = validate_local_path(path)?;
    reveal(path, raw)
}

#[cfg(windows)]
fn open(url: &str) -> Result<(), BrowserError> {
    use windows::{Win32::UI::Shell::ShellExecuteW, core::PCWSTR};

    let operation = "open\0".encode_utf16().collect::<Vec<_>>();
    let target = format!("{url}\0").encode_utf16().collect::<Vec<_>>();
    // SAFETY: both pointers reference NUL-terminated UTF-16 buffers for the synchronous ShellExecuteW call, and no arguments or shell command text are supplied.
    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(operation.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        )
    };
    if result.0 as isize <= 32 {
        Err(BrowserError::Failed)
    } else {
        Ok(())
    }
}

/// Resolves the absolute `%SystemRoot%\explorer.exe` path via Windows Known Folders
/// (`SHGetKnownFolderPath(FOLDERID_Windows)` — `R2`/`P3-10`), preventing relative-name planting.
#[cfg(windows)]
fn resolved_windows_explorer_path() -> Result<std::path::PathBuf, BrowserError> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt as _;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Windows, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

    // SAFETY: `SHGetKnownFolderPath` allocates a NUL-terminated UTF-16 path via COM task allocator
    // that we copy immediately and free unconditionally via `CoTaskMemFree`.
    let raw = unsafe { SHGetKnownFolderPath(&FOLDERID_Windows, KF_FLAG_DEFAULT, None) }
        .map_err(|_| BrowserError::Failed)?;
    let wide = {
        // SAFETY: `raw` is a non-null NUL-terminated UTF-16 string returned by Windows.
        let slice = unsafe { raw.as_wide() };
        OsString::from_wide(slice)
    };
    // SAFETY: `raw.0` was allocated by `SHGetKnownFolderPath` and is freed exactly once.
    unsafe { CoTaskMemFree(Some(raw.0.cast())) };
    let path = std::path::PathBuf::from(wide).join("explorer.exe");
    if !path.is_absolute() || !path.is_file() {
        return Err(BrowserError::Failed);
    }
    Ok(path)
}

#[cfg(windows)]
fn reveal(_path: &Path, raw: &str) -> Result<(), BrowserError> {
    use windows::{Win32::UI::Shell::ShellExecuteW, core::PCWSTR};

    let explorer = resolved_windows_explorer_path()?;
    let explorer_str = explorer.to_str().ok_or(BrowserError::Failed)?;
    let operation = "open\0".encode_utf16().collect::<Vec<_>>();
    let program = format!("{explorer_str}\0")
        .encode_utf16()
        .collect::<Vec<_>>();
    let params = format!("/select,\"{raw}\"\0")
        .encode_utf16()
        .collect::<Vec<_>>();
    // SAFETY: all pointers reference NUL-terminated UTF-16 buffers valid for the synchronous ShellExecuteW call.
    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(operation.as_ptr()),
            PCWSTR(program.as_ptr()),
            PCWSTR(params.as_ptr()),
            PCWSTR::null(),
            windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        )
    };
    if result.0 as isize <= 32 {
        Err(BrowserError::Failed)
    } else {
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn open(url: &str) -> Result<(), BrowserError> {
    spawn_opener("open", &[url])
}

#[cfg(target_os = "macos")]
fn reveal(_path: &Path, raw: &str) -> Result<(), BrowserError> {
    spawn_opener("open", &["-R", raw])
}

#[cfg(target_os = "linux")]
fn open(url: &str) -> Result<(), BrowserError> {
    spawn_opener("xdg-open", &[url])
}

#[cfg(target_os = "linux")]
fn reveal(path: &Path, raw: &str) -> Result<(), BrowserError> {
    let target = if path.is_dir() {
        raw
    } else {
        path.parent().and_then(|p| p.to_str()).unwrap_or(raw)
    };
    spawn_opener("xdg-open", &[target])
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn spawn_opener(program: &str, args: &[&str]) -> Result<(), BrowserError> {
    use std::process::{Command, Stdio};

    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| BrowserError::Failed)?;
    let _ = std::thread::Builder::new()
        .name("system-browser-reap".into())
        .spawn(move || {
            let _ = child.wait();
        });
    Ok(())
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn open(_: &str) -> Result<(), BrowserError> {
    Err(BrowserError::Unavailable)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn reveal(_: &Path, _: &str) -> Result<(), BrowserError> {
    Err(BrowserError::Unavailable)
}
