//! Shared fail-closed OS file actions (`Open externally` + `Reveal in folder`) and their shared
//! cursor-anchored context menu reused by Editor File tabs and the Agent Files tree (`U7`).

use std::path::{Component, Path, PathBuf};

use gpui::{
    AnyElement, App, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _, Pixels,
    Point, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::IconName;
use sage_domain::resource::ResourceRef;

use crate::popover::{
    BoundsCell, PopoverAnchor, PopoverDismissRegistry, PopoverPlacement, clamp_popover_rect,
    popover_menu_row, popover_surface, render_anchored_popover,
};
use crate::state::WorkbenchState;

/// Fail-closed allow-list of non-executable document, media, and source extensions safe to open
/// via the OS default handler (Wave 16 A5: excludes `.exe .bat .cmd .ps1 .vbs .js .jse .py .pyw
/// .dll .url .docm .xlsm .pptm .jar .scr .com .hta .wsf .wsh .reg .appx .msix .msi .lnk .sh`).
const SAFE_EXTERNAL_OPEN_EXTENSIONS: &[&str] = &[
    "txt",
    "md",
    "markdown",
    "rst",
    "log",
    "json",
    "jsonc",
    "yaml",
    "yml",
    "toml",
    "ini",
    "cfg",
    "csv",
    "tsv",
    "xml",
    "css",
    "scss",
    "less",
    "sql",
    "rs",
    "ts",
    "tsx",
    "jsx",
    "c",
    "h",
    "cc",
    "cpp",
    "hpp",
    "go",
    "java",
    "kt",
    "swift",
    "rb",
    "php",
    "lua",
    "zig",
    "dart",
    "r",
    "scala",
    "ex",
    "exs",
    "erl",
    "hs",
    "ml",
    "mli",
    "clj",
    "vim",
    "dockerfile",
    "makefile",
    "gitignore",
    "png",
    "jpg",
    "jpeg",
    "gif",
    "webp",
    "bmp",
    "ico",
    "tif",
    "tiff",
    "avif",
    "pdf",
    "docx",
    "xlsx",
    "pptx",
    "odt",
    "ods",
    "odp",
    "rtf",
    "mp3",
    "wav",
    "ogg",
    "flac",
    "mp4",
    "webm",
    "mov",
];

fn is_unc_or_traversal(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    if raw.starts_with(r"\\") && !raw.starts_with(r"\\?\") {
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

/// Fail-closed gate for `Open externally`: admits only known-safe non-executable extensions on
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

/// Resolves `(project_id, resource)` to a canonical local path strictly contained within the
/// registered workspace root, rejecting UNC paths and traversal.
pub fn resolve_workspace_resource_path(
    state: &WorkbenchState,
    project_id: &str,
    resource: &ResourceRef,
) -> Result<PathBuf, String> {
    let root_path = state
        .runtime
        .project_root_path(project_id, &resource.root_id)
        .ok_or_else(|| "Workspace root not found for this item.".to_owned())?;
    let canon_root = std::fs::canonicalize(&root_path)
        .map_err(|err| format!("Could not resolve workspace root: {err}"))?;
    if is_unc_or_traversal(&canon_root) {
        return Err("Network or UNC paths cannot be opened externally.".to_owned());
    }
    let rel = Path::new(&resource.relative_path);
    if rel.is_absolute() || is_unc_or_traversal(rel) {
        return Err("Invalid workspace path.".to_owned());
    }
    let joined = canon_root.join(rel);
    let canon_target =
        std::fs::canonicalize(&joined).map_err(|err| format!("Path not found: {err}"))?;
    if is_unc_or_traversal(&canon_target) || !canon_target.starts_with(&canon_root) {
        return Err("Path escapes workspace boundary.".to_owned());
    }
    Ok(strip_extended_prefix(&canon_target))
}

/// Opens a verified non-executable local file in the OS default application without shell eval.
pub fn open_path_externally(path: &Path) -> Result<(), String> {
    if !is_safe_external_open_path(path) {
        return Err(
            "Opening this file type externally is blocked for safety. Use Reveal in folder instead."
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

/// Shared cursor-anchored context menu for Editor File tabs and Agent Files-tree rows (`U7`).
pub fn render_file_context_menu(
    menu_id: &'static str,
    target: FileContextMenuTarget,
    host_bounds: &BoundsCell,
    state: Entity<WorkbenchState>,
    window: &Window,
    on_close: impl Fn(&mut App) + Clone + 'static,
    cx: &mut App,
) -> AnyElement {
    let palette = &state.read(cx).palette();
    let vw = f32::from(window.viewport_size().width);
    let vh = f32::from(window.viewport_size().height);
    let container_origin = host_bounds.get().map_or((0.0, 0.0), |b| {
        (f32::from(b.origin.x), f32::from(b.origin.y))
    });
    let menu_w = 196.0;
    let menu_h = if target.is_dir { 44.0 } else { 78.0 };
    let pos = clamp_popover_rect(PopoverPlacement {
        anchor: PopoverAnchor::Cursor(f32::from(target.position.x), f32::from(target.position.y)),
        width: menu_w,
        height: menu_h,
        viewport_w: vw,
        viewport_h: vh,
        container_origin,
        min_left: 8.0,
        prefer_below: true,
        center_horizontally: false,
        gap_above: 2.0,
        gap_below: 2.0,
    });

    let mut card = popover_surface(palette).w(px(menu_w)).gap(px(2.0));
    if !target.is_dir {
        let st = state.clone();
        let pid = target.project_id.clone();
        let res = target.resource.clone();
        let close = on_close.clone();
        card = card.child(
            popover_menu_row(
                SharedString::from(format!("{menu_id}-open-external")),
                Some(IconName::ExternalLink),
                "Open externally",
                false,
                palette,
            )
            .debug_selector(|| "file-ctx-open-external".to_owned())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                PopoverDismissRegistry::unregister(menu_id, cx);
                close(cx);
                st.update(cx, |s, cx| {
                    let result = resolve_workspace_resource_path(s, &pid, &res)
                        .and_then(|p| open_path_externally(&p));
                    if let Err(err) = result {
                        s.push_toast(err, true);
                        cx.notify();
                    }
                });
            }),
        );
    }

    let st_rev = state;
    let pid_rev = target.project_id;
    let res_rev = target.resource;
    let close_rev = on_close.clone();
    card = card.child(
        popover_menu_row(
            SharedString::from(format!("{menu_id}-reveal-folder")),
            Some(IconName::FolderOpen),
            "Reveal in folder",
            false,
            palette,
        )
        .debug_selector(|| "file-ctx-reveal-folder".to_owned())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            PopoverDismissRegistry::unregister(menu_id, cx);
            close_rev(cx);
            st_rev.update(cx, |s, cx| {
                let result = resolve_workspace_resource_path(s, &pid_rev, &res_rev)
                    .and_then(|p| reveal_path_in_folder(&p));
                if let Err(err) = result {
                    s.push_toast(err, true);
                    cx.notify();
                }
            });
        }),
    );

    render_anchored_popover(
        menu_id,
        div().absolute().left(px(pos.left)).top(px(pos.top)),
        card.into_any_element(),
        move |cx| {
            on_close(cx);
            true
        },
        cx,
    )
}
