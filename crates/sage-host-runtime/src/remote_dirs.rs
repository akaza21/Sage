//! Folder listing for the picker that opens a folder on another computer.

use std::path::Path;

use sage_host_protocol::id::RemotePath;
use sage_host_protocol::rpc::{HostRpcError, RemoteDirEntry, WorkspaceOpResponse};

use crate::list_dir::expand_remote_path;

pub(crate) const ALL_DRIVES: &str = "\\";

fn list_drives() -> Result<WorkspaceOpResponse, HostRpcError> {
    let remote_path = |path: String| {
        RemotePath::new(path).map_err(|err| HostRpcError::InvalidRequest {
            message: err.to_string(),
        })
    };
    let mut entries = Vec::new();
    for letter in 'A'..='Z' {
        let drive = format!("{letter}:\\");
        if Path::new(&drive).is_dir() {
            entries.push(RemoteDirEntry {
                name: format!("{letter}:"),
                path: remote_path(drive)?,
            });
        }
    }
    Ok(WorkspaceOpResponse::RemoteDirs {
        current: remote_path(ALL_DRIVES.to_owned())?,
        parent: None,
        entries,
    })
}

#[cfg(windows)]
fn is_part_of_windows(item: &std::fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    const HIDDEN_AND_SYSTEM: u32 = 0x2 | 0x4;
    item.metadata()
        .is_ok_and(|meta| meta.file_attributes() & HIDDEN_AND_SYSTEM == HIDDEN_AND_SYSTEM)
}

#[cfg(not(windows))]
fn is_part_of_windows(_: &std::fs::DirEntry) -> bool {
    false
}

pub(crate) fn list_remote_dirs(
    path: Option<RemotePath>,
) -> Result<WorkspaceOpResponse, HostRpcError> {
    const MAX_REMOTE_DIRS: usize = 500;
    if cfg!(windows)
        && path
            .as_ref()
            .is_some_and(|path| path.as_str() == ALL_DRIVES)
    {
        return list_drives();
    }
    let target = match path {
        Some(raw) if !raw.as_str().trim().is_empty() => expand_remote_path(raw.as_str())?,
        _ => std::env::home_dir()
            .or_else(|| std::env::current_dir().ok())
            .ok_or_else(|| HostRpcError::NotFound {
                message: "Could not determine a starting folder on the remote computer.".into(),
            })?,
    };
    let canonical =
        sage_core::win32_path::simplified(&std::fs::canonicalize(&target).unwrap_or(target));
    if !canonical.is_dir() {
        return Err(HostRpcError::InvalidRequest {
            message: format!("Folder does not exist: {}", canonical.display()),
        });
    }
    let read_dir = std::fs::read_dir(&canonical).map_err(|err| HostRpcError::InvalidRequest {
        message: format!("Could not read folder {}: {err}", canonical.display()),
    })?;
    let mut entries = Vec::new();
    for item in read_dir.flatten() {
        let Ok(ft) = item.file_type() else {
            continue;
        };
        let is_dir = ft.is_dir() || (ft.is_symlink() && item.path().is_dir());
        if !is_dir || is_part_of_windows(&item) {
            continue;
        }
        let name = item.file_name().to_string_lossy().into_owned();
        if name.is_empty() {
            continue;
        }
        let clean_path = sage_core::win32_path::simplified(&item.path());
        let Ok(entry_path) = RemotePath::new(clean_path.to_string_lossy().into_owned()) else {
            continue;
        };
        entries.push(RemoteDirEntry {
            name,
            path: entry_path,
        });
    }
    entries.sort_by(|a, b| {
        let a_dot = a.name.starts_with('.');
        let b_dot = b.name.starts_with('.');
        a_dot
            .cmp(&b_dot)
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
            .then_with(|| a.name.cmp(&b.name))
    });
    entries.truncate(MAX_REMOTE_DIRS);
    let current = RemotePath::new(canonical.to_string_lossy().into_owned()).map_err(|err| {
        HostRpcError::InvalidRequest {
            message: err.to_string(),
        }
    })?;
    let parent = canonical
        .parent()
        .map(|parent| parent.to_string_lossy().into_owned())
        .or_else(|| cfg!(windows).then(|| ALL_DRIVES.to_owned()))
        .and_then(|parent| RemotePath::new(parent).ok());
    Ok(WorkspaceOpResponse::RemoteDirs {
        current,
        parent,
        entries,
    })
}
