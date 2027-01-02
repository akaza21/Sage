//! Cancellable range-read, header-only probing, and off-thread decode helpers for media artifacts (`#1419`, `#1391`).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{Image, ImageFormat, RenderImage, SvgRenderer};
use sage_core::artifacts::{ArtifactMediaManifest, ArtifactMediaSource};
use sage_core::error::AppError;
use sage_core::limits::THUMBNAIL_PREVIEW_MAX_EDGE_PX;
use sage_domain::resource::ResourceRef;
use sage_workbench_store::probe_image_header;

use sage_gpui_core::image_helpers::{
    decode_data_url_image, decode_render_image, image_format_for_path,
};
use sage_gpui_core::runtime::BackendRuntime;

pub(super) const THUMB_MAX_EDGE_PX: u32 = 320;
const MAX_REMOTE_THUMB_SOURCE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone)]
pub(super) struct LoadedMediaImage {
    pub raw: Arc<Image>,
    pub animated: Arc<RenderImage>,
    pub paused_frame: Option<Arc<RenderImage>>,
    pub frame_count: usize,
    pub dimensions: Option<(u32, u32)>,
    pub has_alpha: bool,
    pub local_path: Option<PathBuf>,
}

pub(super) fn resolve_manifest_local_path(
    rt: &BackendRuntime,
    pid: &str,
    m: &ArtifactMediaManifest,
) -> Option<PathBuf> {
    match m.source {
        ArtifactMediaSource::Blob => rt
            .resolve_artifact_blob_path(pid, m.sha256.as_deref()?, m.ext.as_deref()?)
            .ok()?,
        ArtifactMediaSource::Workspace => {
            let root_id = m.root_id.clone()?;
            let relative_path = m.relative_path.clone()?;
            let res = ResourceRef {
                root_id,
                relative_path,
            };
            rt.resolve_resource_path_checked(pid, &res, false)
                .ok()
                .map(|(p, _)| p)
        }
    }
}

fn validate_raster_header(bytes: &[u8], fmt: ImageFormat) -> Result<(), String> {
    if fmt == ImageFormat::Svg {
        return Ok(());
    }
    match probe_image_header(bytes) {
        Ok(_) => Ok(()),
        Err(AppError::ResourceLimit(msg)) => Err(msg),
        Err(_) => Ok(()),
    }
}

pub(crate) fn load_media_image_raw_cancellable(
    rt: &BackendRuntime,
    pid: &str,
    text: &str,
    cancel: &AtomicBool,
) -> Result<(Arc<Image>, bool, Option<PathBuf>), String> {
    let (img, alpha, local, _) = load_media_image_raw_with_version(rt, pid, text, cancel)?;
    Ok((img, alpha, local))
}

type RawMediaWithVersion = (Arc<Image>, bool, Option<PathBuf>, Option<String>);

pub(super) fn load_media_image_raw_with_version(
    rt: &BackendRuntime,
    pid: &str,
    text: &str,
    cancel: &AtomicBool,
) -> Result<RawMediaWithVersion, String> {
    if cancel.load(Ordering::Acquire) {
        return Err("Image load cancelled.".into());
    }
    if let Some(m) = ArtifactMediaManifest::parse(text) {
        let local = resolve_manifest_local_path(rt, pid, &m);
        let (bytes, hint, version_tag) = match m.source {
            ArtifactMediaSource::Blob => {
                let sha = m.sha256.as_deref().ok_or("Missing sha256")?;
                let ext = m.ext.as_deref().ok_or("Missing ext")?;
                let (b, _, ver) = rt
                    .read_artifact_blob_all_cancellable(pid, sha, ext, cancel)
                    .map_err(|e| e.public_message())?;
                (b, format!("x.{ext}"), ver)
            }
            ArtifactMediaSource::Workspace => {
                let root_id = m.root_id.ok_or("Missing rootId")?;
                let relative_path = m.relative_path.ok_or("Missing relativePath")?;
                let res = ResourceRef {
                    root_id,
                    relative_path,
                };
                let (b, _, _, ver) = rt
                    .read_workspace_preview_all_cancellable(pid, &res, cancel)
                    .map_err(|e| e.public_message())?;
                (b, res.relative_path, ver)
            }
        };
        let fmt = image_format_for_path(&hint).ok_or("Unsupported image format.")?;
        validate_raster_header(&bytes, fmt)?;
        let alpha =
            m.has_alpha || matches!(fmt, ImageFormat::Png | ImageFormat::Webp | ImageFormat::Gif);
        return Ok((
            Arc::new(Image::from_bytes(fmt, bytes)),
            alpha,
            local,
            version_tag,
        ));
    }
    let img = decode_data_url_image(text).ok_or("Image preview unavailable.")?;
    let alpha = matches!(
        img.format(),
        ImageFormat::Png | ImageFormat::Webp | ImageFormat::Gif
    );
    Ok((img, alpha, None, None))
}

pub fn load_media_image_raw(
    rt: &BackendRuntime,
    pid: &str,
    text: &str,
) -> Result<(Arc<Image>, bool, Option<PathBuf>), super::DiagramViewerError> {
    let never = AtomicBool::new(false);
    load_media_image_raw_cancellable(rt, pid, text, &never)
        .map_err(super::DiagramViewerError::Media)
}

pub(super) fn load_and_decode(
    rt: &BackendRuntime,
    pid: &str,
    text: &str,
    svg: SvgRenderer,
    cancel: &AtomicBool,
) -> Result<LoadedMediaImage, String> {
    let (raw, has_alpha, local_path) = load_media_image_raw_cancellable(rt, pid, text, cancel)?;
    if cancel.load(Ordering::Acquire) {
        return Err("Image load cancelled.".into());
    }
    let (animated, _, dimensions) =
        decode_render_image(raw.format(), raw.bytes().to_vec(), svg.clone())
            .map_err(|e| e.public_message())?;
    let frame_count = animated.frame_count();
    let paused_frame = (frame_count > 1)
        .then(|| first_frame_png(&animated, svg))
        .flatten();
    Ok(LoadedMediaImage {
        raw,
        animated,
        paused_frame,
        frame_count,
        dimensions,
        has_alpha,
        local_path,
    })
}

/// Loads and decodes a bounded thumbnail after a 64 KiB header-only probe so oversized (>8192px
/// or >8 MiB) remote images fail fast in 1 range RPC instead of downloading 16 MiB (`#1419`, `#1391`).
pub(super) fn load_and_decode_thumbnail(
    rt: &BackendRuntime,
    pid: &str,
    text: &str,
    svg: SvgRenderer,
    cancel: &AtomicBool,
) -> Result<(Arc<RenderImage>, usize, Option<String>), String> {
    if cancel.load(Ordering::Acquire) {
        return Err("Thumbnail load cancelled.".into());
    }
    let (raw, version_tag) = load_thumbnail_source_bytes(rt, pid, text, cancel)?;
    if cancel.load(Ordering::Acquire) {
        return Err("Thumbnail load cancelled.".into());
    }
    let edge = THUMB_MAX_EDGE_PX.min(THUMBNAIL_PREVIEW_MAX_EDGE_PX);
    if let Some((is_png, thumb)) = sage_workbench_store::encode_image_thumbnail(raw.bytes(), edge) {
        let fmt = if is_png {
            ImageFormat::Png
        } else {
            ImageFormat::Jpeg
        };
        let rendered = Image::from_bytes(fmt, thumb)
            .to_image_data(svg)
            .map_err(|e| e.to_string())?;
        return Ok((rendered.clone(), render_image_bytes(&rendered), version_tag));
    }
    let (decoded, _, _) = decode_render_image(raw.format(), raw.bytes().to_vec(), svg.clone())
        .map_err(|e| e.public_message())?;
    let sz = decoded.size(0);
    let (Ok(w), Ok(h)) = (u32::try_from(sz.width.0), u32::try_from(sz.height.0)) else {
        let bytes = render_image_bytes(&decoded);
        return Ok((decoded, bytes, version_tag));
    };
    let Some(bytes) = decoded.as_bytes(0) else {
        let sz_bytes = render_image_bytes(&decoded);
        return Ok((decoded, sz_bytes, version_tag));
    };
    let thumb_png = sage_workbench_store::encode_bgra_thumbnail_png(w, h, bytes, edge)
        .map_err(|e| e.public_message())?;
    let rendered = Image::from_bytes(ImageFormat::Png, thumb_png)
        .to_image_data(svg)
        .map_err(|e| e.to_string())?;
    let sz_bytes = render_image_bytes(&rendered);
    Ok((rendered, sz_bytes, version_tag))
}

fn load_thumbnail_source_bytes(
    rt: &BackendRuntime,
    pid: &str,
    text: &str,
    cancel: &AtomicBool,
) -> Result<(Arc<Image>, Option<String>), String> {
    if let Some(m) = ArtifactMediaManifest::parse(text) {
        match m.source {
            ArtifactMediaSource::Blob => {
                let sha = m.sha256.as_deref().ok_or("Missing sha256")?;
                let ext = m.ext.as_deref().ok_or("Missing ext")?;
                let fmt = image_format_for_path(&format!("x.{ext}"))
                    .ok_or("Unsupported image format.")?;
                let head = rt
                    .probe_artifact_blob_header(pid, sha, ext)
                    .map_err(|e| e.public_message())?;
                validate_raster_header(&head.bytes, fmt)?;
                if head.eof {
                    return Ok((
                        Arc::new(Image::from_bytes(fmt, head.bytes)),
                        Some(head.version_tag),
                    ));
                }
                if head.total_bytes > MAX_REMOTE_THUMB_SOURCE_BYTES {
                    return Err("Image too large for canvas thumbnail preview.".into());
                }
                let (all, _, ver) = rt
                    .read_artifact_blob_all_cancellable(pid, sha, ext, cancel)
                    .map_err(|e| e.public_message())?;
                return Ok((Arc::new(Image::from_bytes(fmt, all)), ver));
            }
            ArtifactMediaSource::Workspace => {
                let root_id = m.root_id.ok_or("Missing rootId")?;
                let relative_path = m.relative_path.ok_or("Missing relativePath")?;
                let fmt =
                    image_format_for_path(&relative_path).ok_or("Unsupported image format.")?;
                let res = ResourceRef {
                    root_id,
                    relative_path,
                };
                let head = rt
                    .probe_workspace_preview_header(pid, &res)
                    .map_err(|e| e.public_message())?;
                validate_raster_header(&head.bytes, fmt)?;
                if head.eof {
                    return Ok((
                        Arc::new(Image::from_bytes(fmt, head.bytes)),
                        head.version_tag,
                    ));
                }
                if head.total_bytes > MAX_REMOTE_THUMB_SOURCE_BYTES {
                    return Err("Image too large for canvas thumbnail preview.".into());
                }
                let (all, _, _, ver) = rt
                    .read_workspace_preview_all_cancellable(pid, &res, cancel)
                    .map_err(|e| e.public_message())?;
                return Ok((Arc::new(Image::from_bytes(fmt, all)), ver));
            }
        }
    }
    let (raw, _, _, ver) = load_media_image_raw_with_version(rt, pid, text, cancel)?;
    Ok((raw, ver))
}

fn render_image_bytes(image: &RenderImage) -> usize {
    let sz = image.size(0);
    usize::try_from(sz.width.0)
        .unwrap_or(0)
        .saturating_mul(usize::try_from(sz.height.0).unwrap_or(0))
        .saturating_mul(4)
        .saturating_mul(image.frame_count().max(1))
}

fn first_frame_png(animated: &RenderImage, svg: SvgRenderer) -> Option<Arc<RenderImage>> {
    let sz = animated.size(0);
    let (w, h) = (
        u32::try_from(sz.width.0).ok()?,
        u32::try_from(sz.height.0).ok()?,
    );
    let png = sage_workbench_store::encode_bgra_png(w, h, animated.as_bytes(0)?).ok()?;
    Image::from_bytes(ImageFormat::Png, png)
        .to_image_data(svg)
        .ok()
}
