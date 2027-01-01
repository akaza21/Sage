//! Off-thread media loader, bounded Canvas thumbnail LRU cache, and animated frame-0 pause.

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    App, Context, Entity, FocusHandle, Global, Image, ImageFormat, RenderImage, SvgRenderer, Task,
};
use sage_core::artifacts::{ArtifactMediaManifest, ArtifactMediaSource};
use sage_domain::resource::ResourceRef;

use super::super::chosen_zoom::StagePlace;
use super::DiagramViewerError;
use sage_gpui_core::image_helpers::{
    decode_data_url_image, decode_render_image, drop_render_image, image_format_for_path,
};
use sage_gpui_core::popover::{BoundsCell, PopoverAnchor};
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::WorkbenchState;

pub(super) const MAX_CANVAS_THUMBS: usize = 24;
const THUMB_MAX_EDGE_PX: u32 = 320;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum BackdropMode {
    #[default]
    Auto,
    Checker,
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MediaMenu {
    Zoom,
    Overflow,
}

const MAX_KEPT_BACKDROPS: usize = 64;

#[derive(Default)]
struct ChosenBackdrops(VecDeque<(StagePlace, BackdropMode)>);

impl Global for ChosenBackdrops {}

fn chosen_backdrop(place: &StagePlace, cx: &App) -> Option<BackdropMode> {
    cx.try_global::<ChosenBackdrops>()?
        .0
        .iter()
        .find(|(at, _)| at == place)
        .map(|(_, mode)| *mode)
}

pub(super) fn keep_backdrop(place: &StagePlace, mode: BackdropMode, cx: &mut App) {
    let kept = &mut cx.default_global::<ChosenBackdrops>().0;
    kept.retain(|(at, _)| at != place);
    if kept.len() >= MAX_KEPT_BACKDROPS {
        kept.pop_front();
    }
    kept.push_back((place.clone(), mode));
}

pub(super) struct MediaUiState {
    pub place: StagePlace,
    pub canvas_mode: bool,
    pub backdrop: BackdropMode,
    pub open_menu: Option<MediaMenu>,
    pub menu_anchor: Option<PopoverAnchor>,
    pub zoom_bounds: BoundsCell,
    pub more_bounds: BoundsCell,
    pub annotate_mode: bool,
    pub playing: bool,
    pub hovered: bool,
    pub focus: FocusHandle,
}

impl MediaUiState {
    pub(super) fn new(place: StagePlace, cx: &mut Context<Self>) -> Self {
        let backdrop = chosen_backdrop(&place, cx).unwrap_or_default();
        Self {
            place,
            canvas_mode: false,
            backdrop,
            open_menu: None,
            menu_anchor: None,
            zoom_bounds: BoundsCell::default(),
            more_bounds: BoundsCell::default(),
            annotate_mode: false,
            playing: true,
            hovered: false,
            focus: cx.focus_handle().tab_stop(true),
        }
    }
}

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

pub(super) struct MediaImageState {
    key: Option<u64>,
    source_key: Option<u64>,
    pub loaded: Option<LoadedMediaImage>,
    pub error: Option<String>,
    task: Option<Task<()>>,
}

impl MediaImageState {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        cx.on_release(|t, cx| t.drop_images(cx)).detach();
        Self {
            key: None,
            source_key: None,
            loaded: None,
            error: None,
            task: None,
        }
    }

    pub(super) fn is_loading(&self) -> bool {
        self.task.is_some()
    }

    fn drop_images(&mut self, cx: &mut App) {
        if let Some(old) = self.loaded.take() {
            drop_loaded(old, cx);
        }
    }

    pub(super) fn sync(
        &mut self,
        pid: &str,
        raw: &str,
        st: &Entity<WorkbenchState>,
        cx: &mut Context<Self>,
    ) {
        let trimmed = raw.trim();
        let ws_rev = is_workspace_manifest(trimmed).then(|| st.read(cx).git_revision);
        let source_key = media_cache_key(pid, trimmed, None);
        let key = media_cache_key(pid, trimmed, ws_rev);
        if self.key == Some(key) {
            return;
        }
        let same_source = self.source_key == Some(source_key);
        (self.key, self.source_key, self.error) = (Some(key), Some(source_key), None);
        if !same_source {
            self.drop_images(cx);
        }
        let (pid, rt) = (pid.to_owned(), st.read(cx).runtime.clone());
        let (svg, text) = (cx.svg_renderer(), trimmed.to_owned());
        self.task = Some(cx.spawn(async move |this, cx| {
            let job = async move { load_and_decode(&rt, &pid, &text, svg) };
            let res = cx.background_executor().spawn(job).await;
            let _ = this.update(cx, |this, cx| {
                if this.key != Some(key) {
                    if let Ok(ok) = res {
                        drop_loaded(ok, cx);
                    }
                    return;
                }
                this.task = None;
                this.drop_images(cx);
                (this.loaded, this.error) = match res {
                    Ok(ok) => (Some(ok), None),
                    Err(e) => (None, Some(e)),
                };
                cx.notify();
            });
        }));
    }
}

pub(super) struct CanvasThumbCache {
    thumbs: HashMap<u64, Arc<RenderImage>>,
    order: VecDeque<u64>,
    pending: HashSet<u64>,
    failed: HashSet<u64>,
}

impl CanvasThumbCache {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        cx.on_release(|t, cx| {
            for (_, img) in t.thumbs.drain() {
                drop_render_image(img, cx);
            }
            t.order.clear();
        })
        .detach();
        Self {
            thumbs: HashMap::new(),
            order: VecDeque::new(),
            pending: HashSet::new(),
            failed: HashSet::new(),
        }
    }

    pub(super) fn get(&self, key: u64) -> Option<Arc<RenderImage>> {
        self.thumbs.get(&key).cloned()
    }

    pub(super) fn ensure(
        &mut self,
        pid: &str,
        raw: &str,
        st: &Entity<WorkbenchState>,
        cx: &mut Context<Self>,
    ) -> u64 {
        let trimmed = raw.trim();
        let ws_rev = is_workspace_manifest(trimmed).then(|| st.read(cx).git_revision);
        let key = media_cache_key(pid, trimmed, ws_rev);
        if self.thumbs.contains_key(&key) {
            self.order.retain(|k| *k != key);
            self.order.push_back(key);
            return key;
        }
        if self.pending.contains(&key) || self.failed.contains(&key) {
            return key;
        }
        self.pending.insert(key);
        let (pid, rt) = (pid.to_owned(), st.read(cx).runtime.clone());
        let (svg, text) = (cx.svg_renderer(), trimmed.to_owned());
        cx.spawn(async move |this, cx| {
            let job = async move { load_and_decode_thumbnail(&rt, &pid, &text, svg) };
            let res = cx.background_executor().spawn(job).await;
            let _ = this.update(cx, |cache, cx| {
                cache.pending.remove(&key);
                match res {
                    Ok(thumb) => {
                        if let Some(old) = cache.thumbs.insert(key, thumb) {
                            drop_render_image(old, cx);
                        }
                        cache.order.retain(|k| *k != key);
                        cache.order.push_back(key);
                        while cache.thumbs.len() > MAX_CANVAS_THUMBS {
                            if let Some(evicted) = cache.order.pop_front()
                                && let Some(img) = cache.thumbs.remove(&evicted)
                            {
                                drop_render_image(img, cx);
                            }
                        }
                    }
                    Err(_) => {
                        if cache.failed.len() >= 128 {
                            cache.failed.clear();
                        }
                        cache.failed.insert(key);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        key
    }
}

fn is_workspace_manifest(trimmed: &str) -> bool {
    ArtifactMediaManifest::parse(trimmed)
        .is_some_and(|m| m.source == ArtifactMediaSource::Workspace)
}

fn media_cache_key(pid: &str, trimmed: &str, ws_rev: Option<u64>) -> u64 {
    let mut h = DefaultHasher::new();
    (pid, trimmed, ws_rev).hash(&mut h);
    h.finish()
}

fn drop_loaded(old: LoadedMediaImage, cx: &mut App) {
    drop_render_image(old.animated, cx);
    if let Some(p) = old.paused_frame {
        drop_render_image(p, cx);
    }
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

pub fn load_media_image_raw(
    rt: &BackendRuntime,
    pid: &str,
    text: &str,
) -> Result<(Arc<Image>, bool, Option<PathBuf>), DiagramViewerError> {
    if let Some(m) = ArtifactMediaManifest::parse(text) {
        let miss = |msg: &str| DiagramViewerError::InvalidInput(msg.into());
        let local = resolve_manifest_local_path(rt, pid, &m);
        let (bytes, hint) = match m.source {
            ArtifactMediaSource::Blob => {
                let sha = m.sha256.as_deref().ok_or_else(|| miss("Missing sha256"))?;
                let ext = m.ext.as_deref().ok_or_else(|| miss("Missing ext"))?;
                let (b, _) = rt
                    .read_artifact_blob_all(pid, sha, ext)
                    .map_err(|e| DiagramViewerError::Io(e.public_message()))?;
                (b, format!("x.{ext}"))
            }
            ArtifactMediaSource::Workspace => {
                let root_id = m.root_id.ok_or_else(|| miss("Missing rootId"))?;
                let relative_path = m
                    .relative_path
                    .ok_or_else(|| miss("Missing relativePath"))?;
                let res = ResourceRef {
                    root_id,
                    relative_path,
                };
                let (b, _, _) = rt
                    .read_workspace_preview_all(pid, &res)
                    .map_err(|e| DiagramViewerError::Io(e.public_message()))?;
                (b, res.relative_path)
            }
        };
        let fmt = image_format_for_path(&hint)
            .ok_or_else(|| DiagramViewerError::Media("Unsupported image format.".into()))?;
        let alpha =
            m.has_alpha || matches!(fmt, ImageFormat::Png | ImageFormat::Webp | ImageFormat::Gif);
        return Ok((Arc::new(Image::from_bytes(fmt, bytes)), alpha, local));
    }
    let img = decode_data_url_image(text)
        .ok_or_else(|| DiagramViewerError::Media("Image preview unavailable.".into()))?;
    let alpha = matches!(
        img.format(),
        ImageFormat::Png | ImageFormat::Webp | ImageFormat::Gif
    );
    Ok((img, alpha, None))
}

fn load_and_decode(
    rt: &BackendRuntime,
    pid: &str,
    text: &str,
    svg: SvgRenderer,
) -> Result<LoadedMediaImage, String> {
    let (raw, has_alpha, local_path) =
        load_media_image_raw(rt, pid, text).map_err(|e| e.to_string())?;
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

fn load_and_decode_thumbnail(
    rt: &BackendRuntime,
    pid: &str,
    text: &str,
    svg: SvgRenderer,
) -> Result<Arc<RenderImage>, String> {
    let (raw, _, _) = load_media_image_raw(rt, pid, text).map_err(|e| e.to_string())?;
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
    let (decoded, _, _) = decode_render_image(raw.format(), raw.bytes().to_vec(), svg.clone())
        .map_err(|e| e.public_message())?;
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
