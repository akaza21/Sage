//! Shared fail-closed OS file actions (`Open Externally` + `Reveal in Folder`) and their shared
//! context menu rows, used by the Explorer, Editor File tabs and the Agent Files tree (`U7`).

use std::path::{Component, Path, PathBuf};

use gpui::{App, Entity, Pixels, Point};
use sage_domain::resource::ResourceRef;

use crate::state::{EditorSideAt, WorkbenchState};
use crate::ui::{ContextMenuItem, copy_and_toast, toast};

/// Small DENY-by-default allow-list of non-executable document and media types safe to open via
/// the OS default handler (`R2`/`U7`). Excludes all scripts, interpreters, code, macros, and
/// executables (`.rb .py .pl .php .lua .ps1 .vbs .js .jse .wsf .hta .cmd .bat .exe .com .msi
/// .lnk .url .scr .cpl .jar .reg .sh .docm .xlsm .pptm`, etc.).
const SAFE_EXTERNAL_OPEN_EXTENSIONS: &[&str] = &[
    // Plain text & documents
    "txt", "md", "mdx", "markdown", "rst", "adoc", "log", "csv", "tsv", "pdf", "rtf", "epub",
    "docx", "xlsx", "pptx", "odt", "ods", "odp", // Images
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tif", "tiff", "avif", // Audio
    "mp3", "wav", "ogg", "flac", "m4a", // Video
    "mp4", "webm", "mov", "mkv",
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
    let runtime = &state.read(cx).runtime;
    let root = runtime.project_root_path(project_id, &resource.root_id)?;
    Some(root.join(&resource.relative_path).components().collect())
}

pub(crate) fn copy_full_path(
    state: &Entity<WorkbenchState>,
    project_id: &str,
    resource: &ResourceRef,
    cx: &mut App,
) {
    if let Some(path) = full_path(state, project_id, resource, cx) {
        copy_and_toast(state, path.to_string_lossy(), "Copied the path", cx);
    }
}

/// Rows that hand a file or folder to the system, for every menu about files (`U7`).
pub fn system_file_rows(
    state: &Entity<WorkbenchState>,
    project_id: &str,
    resource: &ResourceRef,
    is_dir: bool,
) -> Vec<ContextMenuItem> {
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
