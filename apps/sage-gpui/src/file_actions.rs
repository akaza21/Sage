//! Shared fail-closed OS file actions (`Open externally` + `Reveal in folder`) and their shared
//! cursor-anchored context menu reused by Editor File tabs and the Agent Files tree (`U7`).

use std::path::{Component, Path, PathBuf};

use gpui::{
    AnyElement, App, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _, Pixels,
    Point, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::IconName;
use sage_domain::resource::ResourceRef;

use crate::popover::{
    BoundsCell, PopoverAnchor, PopoverDismissRegistry, PopoverPlacement, clamp_popover_rect,
    render_anchored_popover,
};
use crate::state::WorkbenchState;
use crate::ui::{MenuRow, context_menu_surface};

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

fn resolve_via_runtime(
    state: &WorkbenchState,
    project_id: &str,
    resource: &ResourceRef,
    allow_root: bool,
) -> Result<PathBuf, String> {
    let (path, _) = state
        .runtime
        .resolve_resource_path_checked(project_id, resource, allow_root)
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
    pub in_tree: bool,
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
    let opens_beside = target.in_tree && !target.is_dir;
    let menu_w = if opens_beside { 250.0 } else { 200.0 };
    let menu_h = match (target.is_dir, opens_beside) {
        (true, _) => 34.0,
        (_, false) => 58.0,
        (_, true) => 82.0,
    };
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

    let mut card = context_menu_surface(palette).w(px(menu_w));
    if opens_beside {
        let (state, file, close) = (state.clone(), target.resource.clone(), on_close.clone());
        card = card.child(
            MenuRow::new(format!("{menu_id}-open-beside"), "Open to the Side")
                .shortcut(crate::platform::label("Cmd+Enter", "Ctrl+Enter"))
                .icon(IconName::PanelRight)
                .build_compact(palette)
                .debug_selector(|| "file-ctx-open-beside".to_owned())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    PopoverDismissRegistry::unregister(menu_id, cx);
                    close(cx);
                    state.update(cx, |state, cx| {
                        state.open_on_other_side(cx, |state, cx| {
                            state.open_file_tab(file.clone(), cx);
                        });
                    });
                }),
        );
    }
    if !target.is_dir {
        let st = state.clone();
        let pid = target.project_id.clone();
        let res = target.resource.clone();
        let close = on_close.clone();
        card = card.child(
            MenuRow::new(format!("{menu_id}-open-external"), "Open externally")
                .icon(IconName::ExternalLink)
                .build_compact(palette)
                .debug_selector(|| "file-ctx-open-external".to_owned())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    PopoverDismissRegistry::unregister(menu_id, cx);
                    close(cx);
                    st.update(cx, |s, cx| {
                        let result = resolve_via_runtime(s, &pid, &res, false)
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
        MenuRow::new(format!("{menu_id}-reveal-folder"), "Reveal in folder")
            .icon(IconName::FolderOpen)
            .build_compact(palette)
            .debug_selector(|| "file-ctx-reveal-folder".to_owned())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                PopoverDismissRegistry::unregister(menu_id, cx);
                close_rev(cx);
                st_rev.update(cx, |s, cx| {
                    let result = resolve_via_runtime(s, &pid_rev, &res_rev, true)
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
