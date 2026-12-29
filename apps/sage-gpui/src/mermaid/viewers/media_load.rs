//! Off-thread media loader, animated GIF/WebP frame-0 pause extraction, and default-app open.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Image, ImageFormat, RenderImage,
    SvgRenderer, Task,
};
use sage_core::artifacts::{ArtifactMediaManifest, ArtifactMediaSource};
use sage_domain::resource::ResourceRef;

use crate::agent::chat_pane::decode_data_url_image;
use crate::editor::image_tab::{decode_render_image, drop_render_image, image_format_for_path};
use crate::file_actions::open_path_externally;
use crate::runtime::BackendRuntime;
use crate::state::WorkbenchState;
use crate::ui::toast;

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

pub(super) struct MediaUiState {
    pub canvas_mode: bool,
    pub backdrop: BackdropMode,
    pub open_menu: Option<MediaMenu>,
    pub annotate_mode: bool,
    pub playing: bool,
    pub hovered: bool,
    pub focus: FocusHandle,
}

impl MediaUiState {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        Self {
            canvas_mode: false,
            backdrop: BackdropMode::Auto,
            open_menu: None,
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
    pub loaded: Option<LoadedMediaImage>,
    pub error: Option<String>,
    task: Option<Task<()>>,
}

impl MediaImageState {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        cx.on_release(|t, cx| t.drop_images(cx)).detach();
        Self {
            key: None,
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
        let mut h = DefaultHasher::new();
        (pid, raw.trim()).hash(&mut h);
        let key = h.finish();
        if self.key == Some(key) {
            return;
        }
        (self.key, self.error) = (Some(key), None);
        self.drop_images(cx);
        let (pid, rt) = (pid.to_owned(), st.read(cx).runtime.clone());
        let (svg, text) = (cx.svg_renderer(), raw.trim().to_owned());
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
                (this.loaded, this.error) = match res {
                    Ok(ok) => (Some(ok), None),
                    Err(e) => (None, Some(e)),
                };
                cx.notify();
            });
        }));
    }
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

pub(crate) fn load_media_image_raw(
    rt: &BackendRuntime,
    pid: &str,
    text: &str,
) -> Result<(Arc<Image>, bool, Option<PathBuf>), String> {
    if let Some(m) = ArtifactMediaManifest::parse(text) {
        let local = resolve_manifest_local_path(rt, pid, &m);
        let (bytes, hint) = match m.source {
            ArtifactMediaSource::Blob => {
                let sha = m.sha256.as_deref().ok_or("Missing sha256")?;
                let ext = m.ext.as_deref().ok_or("Missing ext")?;
                let (b, _) = rt
                    .read_artifact_blob_all(pid, sha, ext)
                    .map_err(|e| e.public_message())?;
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

fn load_and_decode(
    rt: &BackendRuntime,
    pid: &str,
    text: &str,
    svg: SvgRenderer,
) -> Result<LoadedMediaImage, String> {
    let (raw, has_alpha, local_path) = load_media_image_raw(rt, pid, text)?;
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

pub(super) fn open_media_in_default_app(
    d: &LoadedMediaImage,
    st: &Entity<WorkbenchState>,
    cx: &mut App,
) {
    let out = if let Some(path) = d.local_path.as_ref() {
        open_path_externally(path)
    } else {
        let ext = d.raw.format().extension();
        if !matches!(ext, "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp") {
            Err("Opening this format externally is blocked for safety.".into())
        } else {
            let mut h = DefaultHasher::new();
            d.raw.bytes().hash(&mut h);
            let dir = std::env::temp_dir().join("sage-media-open");
            let path = dir.join(format!("img-{:016x}.{ext}", h.finish()));
            std::fs::create_dir_all(&dir)
                .and_then(|()| std::fs::write(&path, d.raw.bytes()))
                .map_err(|e| e.to_string())
                .and_then(|()| open_path_externally(&path))
        }
    };
    match out {
        Ok(()) => toast(st, "Opened image in default app.", false, cx),
        Err(err) => toast(st, err, true, cx),
    }
}
