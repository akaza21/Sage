//! Authoritative image resolver for Editor Markdown Preview.
//!
//! Only workspace-relative raster images (`png`, `jpg`, `jpeg`, `webp`, `gif`, `bmp`) that pass
//! [`super::classify_markdown_preview_link`] are loaded, via `BackendRuntime::read_image_file`.
//! All `data:`, `http:`, `https:`, `file:`, UNC, traversal, and inline SVG image targets return
//! `None` so `gpui-base` never falls back to decoding untrusted `data:image/svg+xml` via `usvg`
//! (which would read arbitrary local/UNC `<image href>` paths) or fetching remote tracking pixels.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    App, AppContext as _, BorrowAppContext as _, Entity, Global, Image, ImageSource, SharedString,
};
use sage_domain::resource::ResourceRef;
use sage_gpui_core::image_helpers::{decode_workspace_image, format_of_file};
use sage_gpui_core::state::WorkbenchState;

use super::{MarkdownPreviewLink, classify_markdown_preview_link};

const MAX_PREVIEW_IMAGES: usize = 64;
const MAX_PREVIEW_IMAGE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
struct MarkdownPreviewImages {
    project_id: Option<String>,
    kept: HashMap<ResourceRef, Option<Arc<Image>>>,
}

impl Global for MarkdownPreviewImages {}

/// Resolves an inline Markdown image `url` relative to `active_file`.
///
/// Returns `Some(ResourceRef)` strictly for workspace-relative raster image paths (`png`, `jpg`,
/// `jpeg`, `webp`, `gif`, `bmp`) within the active workspace root; blocks `data:`, `http(s):`,
/// `file:`, UNC, absolute/drive paths, `..` root escapes, and inline `.svg` images.
pub fn resolve_markdown_preview_image_target(
    raw_url: &str,
    active_file: &ResourceRef,
) -> Option<ResourceRef> {
    let MarkdownPreviewLink::WorkspaceRelative(resource) =
        classify_markdown_preview_link(raw_url, active_file)
    else {
        return None;
    };
    format_of_file(&resource.relative_path).map(|_| resource)
}

pub(super) fn markdown_preview_image(
    url: SharedString,
    active_file: ResourceRef,
    project_id: String,
    state: Entity<WorkbenchState>,
) -> ImageSource {
    ImageSource::Custom(Arc::new(move |window, cx| {
        let resource = resolve_markdown_preview_image_target(&url, &active_file)?;
        let image = kept_preview_image(&project_id, resource, &state, cx)?;
        image.use_render_image(window, cx).map(Ok)
    }))
}

fn kept_preview_image(
    project_id: &str,
    file: ResourceRef,
    state: &Entity<WorkbenchState>,
    cx: &mut App,
) -> Option<Arc<Image>> {
    let cache = cx.default_global::<MarkdownPreviewImages>();
    if cache.project_id.as_deref() != Some(project_id) {
        let stale = std::mem::take(&mut cache.kept);
        cache.project_id = Some(project_id.to_owned());
        for img in stale.into_values().flatten() {
            img.remove_asset(cx);
        }
    }
    let kept = &mut cx.default_global::<MarkdownPreviewImages>().kept;
    if let Some(img) = kept.get(&file) {
        return img.clone();
    }
    if kept.len() < MAX_PREVIEW_IMAGES {
        kept.insert(file.clone(), None);
        load_preview_image(project_id.to_owned(), file, state, cx);
    }
    None
}

fn load_preview_image(
    project_id: String,
    file: ResourceRef,
    state: &Entity<WorkbenchState>,
    cx: &mut App,
) {
    let runtime = state.read(cx).runtime.clone();
    let pid_bg = project_id.clone();
    let file_bg = file.clone();
    let read =
        cx.background_spawn(async move { decode_workspace_image(&runtime, &pid_bg, &file_bg) });
    let weak = state.downgrade();
    cx.spawn(async move |cx| {
        let Some(img) = read.await else { return };
        let _ = weak.update(cx, |_, cx| {
            cx.update_default_global(|cache: &mut MarkdownPreviewImages, _| {
                if cache.project_id.as_deref() != Some(project_id.as_str()) {
                    return;
                }
                let kept_bytes: usize =
                    cache.kept.values().flatten().map(|i| i.bytes().len()).sum();
                if kept_bytes + img.bytes().len() <= MAX_PREVIEW_IMAGE_BYTES
                    && let Some(slot) = cache.kept.get_mut(&file)
                {
                    *slot = Some(img);
                }
            });
            cx.notify();
        });
    })
    .detach();
}
