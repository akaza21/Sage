use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

use super::candidates::known_install_roots;
use crate::process::environment_variable_bytes;

/// Adds the folders a new terminal would search, which an app started from the desktop does not
/// get, to the end of this process's `PATH`. Agents and their MCP servers inherit the result.
///
/// # Safety
///
/// Outside Windows no other thread may be running, because it could be reading the environment.
pub unsafe fn complete_search_path() {
    let current = std::env::var_os("PATH").unwrap_or_default();
    if cfg!(unix) && current.is_empty() {
        return;
    }
    let known = known_install_roots();
    if let Some(completed) = search_path_with(&current, saved_folders().into_iter().chain(known)) {
        // SAFETY: Windows guards the environment itself; elsewhere the caller runs no other thread.
        unsafe { std::env::set_var("PATH", completed) };
    }
}

/// `current` unchanged, followed by the `added` folders it lacks. `None` when it lacks none
/// or an environment cannot carry the result.
pub fn search_path_with(
    current: &OsStr,
    added: impl IntoIterator<Item = PathBuf>,
) -> Option<OsString> {
    let mut seen: HashSet<OsString> = std::env::split_paths(current).map(|p| key(&p)).collect();
    let missing = added
        .into_iter()
        .filter(|folder| folder.is_absolute() && seen.insert(key(folder)))
        .filter_map(|folder| std::env::join_paths([folder]).ok())
        .collect::<Vec<_>>();
    let mut completed = current.to_owned();
    for folder in &missing {
        if !completed.is_empty() {
            completed.push(if cfg!(windows) { ";" } else { ":" });
        }
        completed.push(folder);
    }
    (!missing.is_empty() && environment_variable_bytes(OsStr::new("PATH"), &completed).is_ok())
        .then_some(completed)
}

fn key(folder: &Path) -> OsString {
    let plain: PathBuf = folder.components().collect();
    if cfg!(windows) {
        plain.into_os_string().to_ascii_lowercase()
    } else {
        plain.into_os_string()
    }
}

#[cfg(not(windows))]
fn saved_folders() -> Vec<PathBuf> {
    Vec::new()
}

/// The machine's and the user's saved `Path`, which installers change while Sage runs.
#[cfg(windows)]
fn saved_folders() -> Vec<PathBuf> {
    use windows_sys::{
        Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
        w,
    };
    [
        (
            HKEY_LOCAL_MACHINE,
            w!("SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment"),
        ),
        (HKEY_CURRENT_USER, w!("Environment")),
    ]
    .into_iter()
    .filter_map(|(hive, environment)| read_saved_path(hive, environment))
    .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
    .collect()
}

#[cfg(windows)]
fn read_saved_path(
    hive: windows_sys::Win32::System::Registry::HKEY,
    environment: windows_sys::core::PCWSTR,
) -> Option<OsString> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::{
        Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW},
        w,
    };

    let mut value = vec![0_u16; super::PATH_BYTES_MAX];
    let mut bytes = u32::try_from(value.len() * 2).ok()?;
    // SAFETY: both names are NUL-terminated, and `value` is writable for `bytes` bytes.
    let status = unsafe {
        RegGetValueW(
            hive,
            environment,
            w!("Path"),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let saved = value
        .get(..bytes as usize / 2)?
        .split(|unit| *unit == 0)
        .next()?;
    (status == 0).then(|| OsString::from_wide(saved))
}
