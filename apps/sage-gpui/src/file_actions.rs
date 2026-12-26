//! Shared fail-closed OS file actions (`Open Externally`, `Reveal in Folder`, and remote
//! `Copy remote path` + `Download file`) used by Explorer, Editor File tabs, and Agent Files (`U7`, `M2b`).

use std::path::{Component, Path, PathBuf};

use gpui::{App, Entity, Pixels, Point};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::{HostId, RemoteOsKind, RemotePath};

use crate::state::{EditorSideAt, WorkbenchState};
use crate::ui::{ContextMenuItem, copy_and_toast, toast};

/// Small DENY-by-default allow-list of non-executable document and media types safe to open via
/// the OS default handler (`R2`/`U7`).
const SAFE_EXTERNAL_OPEN_EXTENSIONS: &[&str] = &[
    "txt", "md", "mdx", "markdown", "rst", "adoc", "log", "csv", "tsv", "pdf", "rtf", "epub",
    "docx", "xlsx", "pptx", "odt", "ods", "odp", "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico",
    "tif", "tiff", "avif", "mp3", "wav", "ogg", "flac", "m4a", "mp4", "webm", "mov", "mkv",
];

fn is_unc_or_traversal(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    if (raw.starts_with(r"\\") && !raw.starts_with(r"\\?\")) || raw.starts_with("//") {
        return true;
    }
    if raw.to_ascii_lowercase().starts_with(r"\\?\unc\") {
        return true;
    }
    path.components().any(|c| matches!(c, Component::ParentDir))
}

fn strip_extended_prefix(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(raw) = path.to_str()
            && let Some(stripped) = raw.strip_prefix(r"\\?\")
        {
            return PathBuf::from(stripped);
        }
    }
    path.to_path_buf()
}

/// Fail-closed gate for `Open Externally`: admits only known-safe non-executable extensions on
/// local, non-UNC paths without parent-directory traversal (`U7`, Wave 16 A5).
pub fn is_safe_external_open_path(path: &Path) -> bool {
    if is_unc_or_traversal(path) {
        return false;
    }
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let lower = ext.to_ascii_lowercase();
    SAFE_EXTERNAL_OPEN_EXTENSIONS.contains(&lower.as_str())
}

fn checked_path(
    state: &WorkbenchState,
    project_id: &str,
    resource: &ResourceRef,
) -> Result<PathBuf, String> {
    if state.active_host_id().is_remote() {
        return Err("Remote files cannot be opened or revealed locally.".to_owned());
    }
    let (path, _) = state
        .runtime
        .resolve_resource_path_checked(project_id, resource, true)
        .map_err(|err| err.to_string())?;
    if is_unc_or_traversal(&path) {
        return Err("Network or UNC paths cannot be opened externally.".to_owned());
    }
    Ok(strip_extended_prefix(&path))
}

/// Opens a verified non-executable local file in the OS default application without shell eval.
pub fn open_path_externally(path: &Path) -> Result<(), String> {
    if !is_safe_external_open_path(path) {
        return Err(
            "Opening this file type externally is blocked for safety. Use Reveal in Folder instead."
                .to_owned(),
        );
    }
    if !path.is_file() {
        return Err("Only files can be opened externally.".to_owned());
    }
    let clean = strip_extended_prefix(path);
    sage_acp_core::open_local_file(&clean).map_err(|_| "Could not open file externally.".to_owned())
}

/// Reveals a local file or folder in the OS file manager (Windows Explorer / Finder / xdg-open).
pub fn reveal_path_in_folder(path: &Path) -> Result<(), String> {
    if is_unc_or_traversal(path) {
        return Err("Network or UNC paths cannot be revealed.".to_owned());
    }
    if !path.exists() {
        return Err("Path no longer exists on disk.".to_owned());
    }
    let clean = strip_extended_prefix(path);
    sage_acp_core::reveal_local_path(&clean)
        .map_err(|_| "Could not reveal path in folder.".to_owned())
}

/// Formats a remote resource path using `RemoteOsKind` separator rules without `PathBuf`.
pub fn format_remote_resource_path(
    root: Option<&str>,
    relative_path: &str,
    os: RemoteOsKind,
) -> String {
    if let Some(root_str) = root.filter(|s| !s.trim().is_empty())
        && let Ok(base) = RemotePath::new(root_str)
        && let Ok(joined) = base.join_display(os, relative_path)
    {
        return joined.as_str().to_owned();
    }
    if os == RemoteOsKind::Windows {
        relative_path.replace('/', "\\")
    } else {
        relative_path.replace('\\', "/")
    }
}

pub fn sanitize_download_filename(relative_path: &str) -> Option<String> {
    let base = relative_path
        .rsplit(['/', '\\'])
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")?;
    if base
        .chars()
        .any(|c| c.is_control() || matches!(c, '/' | '\\' | '\0'))
    {
        return None;
    }
    Some(base.to_owned())
}

fn user_downloads_dir() -> PathBuf {
    #[cfg(windows)]
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let p = PathBuf::from(profile).join("Downloads");
        if p.is_dir() {
            return p;
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let p = PathBuf::from(home).join("Downloads");
        if p.is_dir() {
            return p;
        }
    }
    std::env::temp_dir()
}

fn unique_download_path(dir: &Path, filename: &str) -> PathBuf {
    let candidate = dir.join(filename);
    if !candidate.exists() {
        return candidate;
    }
    let stem = Path::new(filename)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(filename);
    let ext = Path::new(filename).extension().and_then(|e| e.to_str());
    for i in 1..=999 {
        let next = match ext {
            Some(e) => format!("{stem} ({i}).{e}"),
            None => format!("{stem} ({i})"),
        };
        let path = dir.join(next);
        if !path.exists() {
            return path;
        }
    }
    dir.join(format!("{stem}-{}", uuid::Uuid::new_v4().simple()))
}

#[derive(Debug, Clone)]
pub struct FileContextMenuTarget {
    pub project_id: String,
    pub resource: ResourceRef,
    pub is_dir: bool,
    pub position: Point<Pixels>,
}

pub(crate) fn hand_to_system(
    state: &Entity<WorkbenchState>,
    project_id: &str,
    resource: &ResourceRef,
    open: fn(&Path) -> Result<(), String>,
    cx: &mut App,
) {
    let path = checked_path(state.read(cx), project_id, resource);
    if let Err(err) = path.and_then(|path| open(&path)) {
        toast(state, err, true, cx);
    }
}

pub(crate) fn full_path(
    state: &Entity<WorkbenchState>,
    project_id: &str,
    resource: &ResourceRef,
    cx: &App,
) -> Option<PathBuf> {
    let s = state.read(cx);
    if s.active_host_id().is_remote() {
        return None;
    }
    let root = s.runtime.project_root_path(project_id, &resource.root_id)?;
    Some(root.join(&resource.relative_path).components().collect())
}

fn copy_remote_full_path(
    state: &Entity<WorkbenchState>,
    host_id: HostId,
    host_os: RemoteOsKind,
    project_id: &str,
    resource: &ResourceRef,
    cx: &mut App,
) {
    let cached = match host_id {
        HostId::Remote(iid) => {
            state
                .read(cx)
                .runtime
                .cached_remote_root_path(iid, project_id, &resource.root_id)
        }
        HostId::Local => None,
    };
    if let Some(root) = cached {
        let formatted =
            format_remote_resource_path(Some(root.as_str()), &resource.relative_path, host_os);
        copy_and_toast(state, formatted, "Copied remote path", cx);
        return;
    }
    let runtime = state.read(cx).runtime.clone();
    let pid = project_id.to_owned();
    let root_id = resource.root_id.clone();
    let rel = resource.relative_path.clone();
    let st = state.clone();
    cx.spawn(async move |cx| {
        let root = runtime
            .fetch_project_root_paths_for_host(host_id, &pid)
            .await
            .ok()
            .and_then(|roots| {
                roots
                    .into_iter()
                    .find(|(id, _)| *id == root_id)
                    .map(|(_, path)| path)
            });
        let formatted =
            format_remote_resource_path(root.as_ref().map(RemotePath::as_str), &rel, host_os);
        cx.update(|cx| copy_and_toast(&st, formatted, "Copied remote path", cx));
    })
    .detach();
}

pub(crate) fn copy_full_path(
    state: &Entity<WorkbenchState>,
    project_id: &str,
    resource: &ResourceRef,
    cx: &mut App,
) {
    let (host_id, host_os) = {
        let s = state.read(cx);
        (s.active_host_id(), s.active_host_os())
    };
    if host_id.is_remote() {
        copy_remote_full_path(state, host_id, host_os, project_id, resource, cx);
        return;
    }
    if let Some(path) = full_path(state, project_id, resource, cx) {
        copy_and_toast(state, path.to_string_lossy(), "Copied the path", cx);
    }
}

pub(crate) fn download_remote_file(
    state: &Entity<WorkbenchState>,
    host_id: HostId,
    project_id: &str,
    resource: &ResourceRef,
    cx: &mut App,
) {
    let Some(filename) = sanitize_download_filename(&resource.relative_path) else {
        toast(state, "Invalid remote filename for download.", true, cx);
        return;
    };
    let runtime = state.read(cx).runtime.clone();
    let pid = project_id.to_owned();
    let res = resource.clone();
    let st = state.clone();
    cx.spawn(async move |cx| {
        let data = runtime
            .read_workspace_file_for_download(host_id, &pid, res)
            .await;
        let outcome = match data {
            Ok(bytes) => {
                cx.background_executor()
                    .spawn(async move {
                        let dir = user_downloads_dir();
                        let dest = unique_download_path(&dir, &filename);
                        std::fs::write(&dest, &bytes)
                            .map(|_| dest)
                            .map_err(|e| format!("Download failed: {e}"))
                    })
                    .await
            }
            Err(err) => Err(format!("Download failed: {err}")),
        };
        cx.update(|cx| match outcome {
            Ok(dest) => toast(&st, format!("Downloaded to {}", dest.display()), false, cx),
            Err(msg) => toast(&st, msg, true, cx),
        });
    })
    .detach();
}

/// Rows that hand a file or folder to the system (`Local`), or offer remote path copy & download (`Remote`).
pub fn system_file_rows(
    state: &Entity<WorkbenchState>,
    host_id: HostId,
    host_os: RemoteOsKind,
    project_id: &str,
    resource: &ResourceRef,
    is_dir: bool,
) -> Vec<ContextMenuItem> {
    if host_id.is_remote() {
        let copy_state = state.clone();
        let copy_pid = project_id.to_owned();
        let copy_res = resource.clone();
        let copy_row = ContextMenuItem::new(
            "file-ctx-copy-remote-path",
            "Copy remote path",
            move |_, cx| {
                copy_remote_full_path(&copy_state, host_id, host_os, &copy_pid, &copy_res, cx);
            },
        );
        let download_row = (!is_dir).then(|| {
            let dl_state = state.clone();
            let dl_pid = project_id.to_owned();
            let dl_res = resource.clone();
            ContextMenuItem::new("file-ctx-download", "Download file", move |_, cx| {
                download_remote_file(&dl_state, host_id, &dl_pid, &dl_res, cx);
            })
        });
        return std::iter::once(copy_row).chain(download_row).collect();
    }

    let row = |id, label, open: fn(&Path) -> Result<(), String>| {
        let (state, project_id) = (state.clone(), project_id.to_owned());
        let resource = resource.clone();
        ContextMenuItem::new(id, label, move |_, cx| {
            hand_to_system(&state, &project_id, &resource, open, cx);
        })
    };
    let open = (!is_dir).then(|| {
        row(
            "file-ctx-open-external",
            "Open Externally",
            open_path_externally,
        )
    });
    let reveal = row(
        "file-ctx-reveal-folder",
        "Reveal in Folder",
        reveal_path_in_folder,
    );
    open.into_iter().chain([reveal]).collect()
}

#[derive(Clone)]
pub(crate) enum MenuTarget {
    TreeEntry { resource: ResourceRef, is_dir: bool },
    Tab { at: EditorSideAt, tab_id: String },
    Worktree { root_id: String, path: PathBuf },
    ActivityBar,
}

#[derive(Clone)]
pub(crate) struct FileMenu {
    pub target: MenuTarget,
    pub position: Point<Pixels>,
}
