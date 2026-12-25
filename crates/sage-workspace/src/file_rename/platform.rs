use std::path::Path;

use crate::RootIdentity;

pub(crate) struct ParentAuthority<'a> {
    pub(crate) root: &'a Path,
    pub(crate) expected_root: RootIdentity,
    pub(crate) relative_path: &'a str,
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::open_parent;
#[cfg(windows)]
pub(super) use windows::rename_noreplace;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) use unix::rename_noreplace;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub(super) fn rename_noreplace(
    _from: ParentAuthority<'_>,
    _to: ParentAuthority<'_>,
    _names: (&str, &str),
    _allows_folder: bool,
) -> sage_core::error::AppResult<()> {
    Err(sage_core::error::AppError::Unsupported(
        "renaming safely is unavailable on this platform".into(),
    ))
}
