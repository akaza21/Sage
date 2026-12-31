//! Cancellable range-read and off-thread decode helpers for media artifacts (`#1419`).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{Image, ImageFormat, RenderImage, SvgRenderer};
use sage_core::artifacts::{
    ArtifactMediaManifest, ArtifactMediaSource, MAX_ARTIFACT_BLOB_BYTES,
    MAX_ARTIFACT_BLOB_CHUNK_BYTES,
};
use sage_domain::resource::ResourceRef;

use crate::agent::chat_pane::decode_data_url_image;
use crate::editor::image_tab::{decode_render_image, image_format_for_path};
use crate::runtime::BackendRuntime;

pub(super) const THUMB_MAX_EDGE_PX: u32 = 320;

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

fn read_blob_range_cancellable(
    rt: &BackendRuntime,
    pid: &str,
    sha: &str,
    ext: &str,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut offset = 0u64;
    let mut expected_tag: Option<String> = None;
    for _ in 0..8 {
        if cancel.load(Ordering::Acquire) {
            return Err("Image load cancelled.".into());
        }
        let chunk = rt
            .read_artifact_blob_range(pid, sha, ext, offset, MAX_ARTIFACT_BLOB_CHUNK_BYTES)
            .map_err(|e| e.public_message())?;
        if chunk.total_bytes > MAX_ARTIFACT_BLOB_BYTES as u64 {
            return Err("Image payload exceeds 16 MiB.".into());
        }
        if out.is_empty() && chunk.total_bytes > 0 {
            out.reserve(chunk.total_bytes as usize);
        }
        if let Some(tag) = &expected_tag {
            if tag != &chunk.version_tag {
                return Err("Image changed while reading.".into());
            }
        } else {
            expected_tag = Some(chunk.version_tag);
        }
        let len = chunk.bytes.len() as u64;
        out.extend_from_slice(&chunk.bytes);
        if out.len() > MAX_ARTIFACT_BLOB_BYTES {
            return Err("Image payload exceeds 16 MiB.".into());
        }
        offset = offset.saturating_add(len);
        if chunk.eof || len == 0 {
            break;
        }
    }
    Ok(out)
}

pub(crate) fn load_media_image_raw_cancellable(
    rt: &BackendRuntime,
    pid: &str,
    text: &str,
    cancel: &AtomicBool,
) -> Result<(Arc<Image>, bool, Option<PathBuf>), String> {
    if cancel.load(Ordering::Acquire) {
        return Err("Image load cancelled.".into());
    }
    if let Some(m) = ArtifactMediaManifest::parse(text) {
        let local = resolve_manifest_local_path(rt, pid, &m);
        let (bytes, hint) = match m.source {
            ArtifactMediaSource::Blob => {
                let sha = m.sha256.as_deref().ok_or("Missing sha256")?;
                let ext = m.ext.as_deref().ok_or("Missing ext")?;
                let b = read_blob_range_cancellable(rt, pid, sha, ext, cancel)?;
                (b, format!("x.{ext}"))
            }
            ArtifactMediaSource::Workspace => {
                let root_id = m.root_id.ok_or("Missing rootId")?;
                let relative_path = m.relative_path.ok_or("Missing relativePath")?;
                let res = ResourceRef {
                    root_id,
                    relative_path,
                };
                let (b, _, _) = rt
                    .read_workspace_preview_all(pid, &res)
                    .map_err(|e| e.public_message())?;
                (b, res.relative_path)
            }
        };
        let fmt = image_format_for_path(&hint).ok_or("Unsupported image format.")?;
        let alpha =
            m.has_alpha || matches!(fmt, ImageFormat::Png | ImageFormat::Webp | ImageFormat::Gif);
        return Ok((Arc::new(Image::from_bytes(fmt, bytes)), alpha, local));
    }
    let img = decode_data_url_image(text).ok_or("Image preview unavailable.")?;
    let alpha = matches!(
        img.format(),
        ImageFormat::Png | ImageFormat::Webp | ImageFormat::Gif
    );
    Ok((img, alpha, None))
}

pub(crate) fn load_media_image_raw(
    rt: &BackendRuntime,
    pid: &str,
    text: &str,
) -> Result<(Arc<Image>, bool, Option<PathBuf>), String> {
    let never = AtomicBool::new(false);
    load_media_image_raw_cancellable(rt, pid, text, &never)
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
        decode_render_image(raw.format(), raw.bytes().to_vec(), svg.clone())?;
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

pub(super) fn load_and_decode_thumbnail(
    rt: &BackendRuntime,
    pid: &str,
    text: &str,
    svg: SvgRenderer,
) -> Result<Arc<RenderImage>, String> {
    let (raw, _, _) = load_media_image_raw(rt, pid, text)?;
    if let Some((is_png, thumb)) =
        sage_workbench_store::encode_image_thumbnail(raw.bytes(), THUMB_MAX_EDGE_PX)
    {
        let fmt = if is_png {
            ImageFormat::Png
        } else {
            ImageFormat::Jpeg
        };
        return Image::from_bytes(fmt, thumb)
            .to_image_data(svg)
            .map_err(|e| e.to_string());
    }
    let (decoded, _, _) = decode_render_image(raw.format(), raw.bytes().to_vec(), svg.clone())?;
    let sz = decoded.size(0);
    let (Ok(w), Ok(h)) = (u32::try_from(sz.width.0), u32::try_from(sz.height.0)) else {
        return Ok(decoded);
    };
    let Some(bytes) = decoded.as_bytes(0) else {
        return Ok(decoded);
    };
    let thumb_png = sage_workbench_store::encode_bgra_thumbnail_png(w, h, bytes, THUMB_MAX_EDGE_PX)
        .map_err(|e| e.public_message())?;
    Image::from_bytes(ImageFormat::Png, thumb_png)
        .to_image_data(svg)
        .map_err(|e| e.to_string())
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
