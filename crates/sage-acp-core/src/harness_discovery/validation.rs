use std::{
    ffi::OsStr,
    path::{Component, Path, PathBuf},
};

use super::{HarnessExecutable, PATH_BYTES_MAX};

macro_rules! launchers {
    ($name:literal) => {
        if cfg!(windows) {
            &[
                concat!($name, ".exe"),
                concat!($name, ".cmd"),
                concat!($name, ".bat"),
            ]
        } else {
            &[$name]
        }
    };
}

pub(crate) fn expected_basenames(harness: HarnessExecutable) -> &'static [&'static str] {
    match harness {
        HarnessExecutable::Antigravity if cfg!(windows) => &["agy.exe"],
        HarnessExecutable::Antigravity => &["agy"],
        HarnessExecutable::Codex => launchers!("codex"),
        HarnessExecutable::Claude => launchers!("claude"),
        HarnessExecutable::Pi => launchers!("pi"),
        HarnessExecutable::Gemini => launchers!("gemini"),
        HarnessExecutable::OpenCode => launchers!("opencode"),
        HarnessExecutable::CursorAgent => launchers!("cursor-agent"),
        HarnessExecutable::OhMyPi => launchers!("omp"),
    }
}

pub fn authentic_harness_file(path: &Path, expected_basename: &str) -> bool {
    let named = path.file_name().is_some_and(|name| {
        if cfg!(windows) {
            name.to_str()
                .is_some_and(|name| name.eq_ignore_ascii_case(expected_basename))
        } else {
            name == expected_basename
        }
    });
    #[cfg(unix)]
    let native = || super::native_claude::target(path).is_some();
    #[cfg(not(unix))]
    let native = || false;
    named && (authentic_regular_file(path) || native())
}

pub fn authentic_regular_file(path: &Path) -> bool {
    resolve_local_file(path).is_some()
}

pub fn clean_display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    #[cfg(windows)]
    if let Some(stripped) = text.strip_prefix(r"\\?\")
        && matches!(stripped.as_bytes(), [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic())
    {
        return stripped.to_owned();
    }
    text.into_owned()
}

pub fn validate_override_file(path: &Path) -> Result<PathBuf, &'static str> {
    let raw = path.to_str().ok_or("Executable path is not valid UTF-8.")?;
    if raw.is_empty()
        || raw.len() > 1024
        || raw.chars().any(char::is_control)
        || path_native_bytes(path.as_os_str()) > PATH_BYTES_MAX
    {
        return Err("Executable path must be a non-empty path up to 1024 characters.");
    }
    if !path.is_absolute() || !is_plain(path) {
        return Err("Executable path must be an absolute local path without relative segments.");
    }
    let parent = path
        .parent()
        .ok_or("Executable path must sit in a local directory.")?;
    if !is_local_probe_root(parent) {
        return Err(
            "Executable path must sit on a local drive (UNC and network paths are not allowed).",
        );
    }
    #[cfg(unix)]
    if super::native_claude::target(path).is_some() {
        return Ok(path.to_path_buf());
    }
    let meta = std::fs::metadata(path).map_err(|_| "Executable file does not exist.")?;
    if meta.is_dir() {
        return Err("Path points to a directory, not an executable file.");
    }
    if !meta.is_file() {
        return Err("Path does not point to a regular executable file.");
    }
    let canonical = path
        .canonicalize()
        .map_err(|_| "Could not resolve executable path on disk.")?;
    let canonical_parent = canonical
        .parent()
        .ok_or("Executable path must sit in a local directory.")?;
    if !is_local_probe_root(canonical_parent) {
        return Err("Resolved executable path leaves local storage.");
    }
    let canonical_meta =
        std::fs::metadata(&canonical).map_err(|_| "Could not inspect resolved executable.")?;
    if !canonical_meta.is_file() {
        return Err("Resolved executable is not a regular local file.");
    }
    #[cfg(windows)]
    {
        let ext = canonical
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase);
        if !matches!(ext.as_deref(), Some("exe" | "cmd" | "bat")) {
            return Err("On Windows, select a .exe, .cmd, or .bat executable.");
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if canonical_meta.permissions().mode() & 0o111 == 0 {
            return Err("File is not executable (missing execute permission).");
        }
    }
    Ok(canonical)
}

pub fn authentic_descendant_file(root: &Path, relative: impl AsRef<Path>) -> bool {
    let relative = relative.as_ref();
    if resolve_local_dir(root).is_none()
        || relative.as_os_str().is_empty()
        || has_aliased_segment(relative)
        || relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return false;
    }
    let candidate = root.join(relative);
    resolve_local_file(&candidate).is_some()
}

pub(crate) fn resolve_local_dir(dir: &Path) -> Option<PathBuf> {
    let canonical = is_local_probe_root(dir)
        .then(|| dir.canonicalize().ok())
        .flatten()?;
    (is_local_probe_root(&canonical) && canonical.is_dir()).then_some(canonical)
}

pub(crate) fn resolve_local_file(path: &Path) -> Option<PathBuf> {
    if !is_plain(path) || !is_local_probe_root(path.parent()?) {
        return None;
    }
    let canonical = path.canonicalize().ok()?;
    (path_native_bytes(canonical.as_os_str()) <= PATH_BYTES_MAX
        && is_local_probe_root(canonical.parent()?)
        && canonical.is_file())
    .then_some(canonical)
}

fn is_plain(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path_native_bytes(path.as_os_str()) <= PATH_BYTES_MAX
        && !has_aliased_segment(path)
        && !path
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::CurDir))
}

pub fn is_local_probe_root(dir: &Path) -> bool {
    if !is_plain(dir) {
        return false;
    }
    #[cfg(windows)]
    {
        use std::{os::windows::ffi::OsStrExt, path::Prefix};
        let Some(Component::Prefix(prefix)) = dir.components().next() else {
            return false;
        };
        if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) || !dir.is_absolute()
        {
            return false;
        }
        let mut volume = PathBuf::from(prefix.as_os_str());
        volume.push(r"\");
        let mut wide: Vec<u16> = volume.as_os_str().encode_wide().collect();
        wide.push(0);
        const DRIVE_REMOVABLE: u32 = 2;
        const DRIVE_FIXED: u32 = 3;
        const DRIVE_RAMDISK: u32 = 6;
        matches!(
            // SAFETY: `wide` is a NUL-terminated UTF-16 root path that outlives the call.
            unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(wide.as_ptr()) },
            DRIVE_REMOVABLE | DRIVE_FIXED | DRIVE_RAMDISK
        )
    }
    #[cfg(not(windows))]
    {
        dir.is_absolute()
    }
}

fn has_aliased_segment(path: &Path) -> bool {
    path.as_os_str()
        .as_encoded_bytes()
        .split(|byte| *byte == b'/' || (cfg!(windows) && *byte == b'\\'))
        .any(|segment| {
            segment == b"." || (cfg!(windows) && matches!(segment.last(), Some(b'.' | b' ')))
        })
}

fn path_native_bytes(path: &OsStr) -> usize {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        path.encode_wide().count().saturating_mul(2)
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_bytes().len()
    }
}
