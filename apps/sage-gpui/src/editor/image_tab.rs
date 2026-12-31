//! Native GPU image preview tab (`ImageTabView`) and shared format/header helpers.

use std::path::Path;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Entity, Image, ImageFormat, ImageSource, ObjectFit, RenderImage,
    SharedString, SvgRenderer, Task, Window, canvas, div, fill, img, point, prelude::*, px, size,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{h_flex, v_flex};
use sage_domain::resource::ResourceRef;
use sage_editor::DiskFileStat;

use crate::state::WorkbenchState;
use crate::theme::{SagePalette, ui_px};

pub(crate) use super::image_size::image_dimensions;
use super::path_bar::PathBar;
use crate::ui::{SegmentSize, segment_pill, segmented_bar};

pub(crate) fn image_format_for_path(path: &str) -> Option<ImageFormat> {
    let ext = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "webp" => Some(ImageFormat::Webp),
        "gif" => Some(ImageFormat::Gif),
        "bmp" => Some(ImageFormat::Bmp),
        "svg" => Some(ImageFormat::Svg),
        _ => None,
    }
}

pub(crate) fn image_format_label(f: ImageFormat) -> String {
    match f {
        ImageFormat::Jpeg => "JPEG".into(),
        _ => f.extension().to_ascii_uppercase(),
    }
}

pub(crate) fn format_byte_size(bytes: usize) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KiB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MiB", bytes as f64 / 1_048_576.0),
    }
}

pub(crate) fn image_facts(bytes: usize, dimensions: Option<(u32, u32)>) -> String {
    let dimensions = dimensions.map(|(width, height)| format!("{width} × {height}"));
    let bytes = (bytes > 0).then(|| format_byte_size(bytes));
    let facts: Vec<_> = dimensions.into_iter().chain(bytes).collect();
    facts.join(" · ")
}

const MAX_IMAGE_EDGE_PX: u32 = 8192;

/// Evicts a GPU `RenderImage` from every window's sprite atlas, including the currently
/// updating window (which GPUI temporarily removes from `cx.windows` during render/listeners).
pub fn drop_render_image(image: Arc<RenderImage>, cx: &mut App) {
    let deferred = image.clone();
    cx.drop_image(image, None);
    cx.defer(move |cx| {
        cx.drop_image(deferred, None);
    });
}

pub(crate) type DecodedImage = (Arc<RenderImage>, usize, Option<(u32, u32)>);

pub(crate) fn decode_render_image(
    format: ImageFormat,
    bytes: Vec<u8>,
    svg_renderer: SvgRenderer,
) -> Result<DecodedImage, String> {
    let (len, parsed) = (bytes.len(), image_dimensions(format, &bytes));
    if let Some((w, h)) = parsed
        && (w > MAX_IMAGE_EDGE_PX || h > MAX_IMAGE_EDGE_PX)
    {
        return Err(format!(
            "Image dimensions {w}×{h} exceed {MAX_IMAGE_EDGE_PX}px limit."
        ));
    }
    let image = Image::from_bytes(format, bytes)
        .to_image_data(svg_renderer)
        .map_err(|e| e.to_string())?;
    let dims = parsed.or_else(|| {
        let s = image.size(0);
        (s.width.0 > 0 && s.height.0 > 0).then_some((s.width.0 as u32, s.height.0 as u32))
    });
    Ok((image, len, dims))
}

pub(crate) fn render_checkerboard_backdrop(p: SagePalette) -> AnyElement {
    let (tile_a, tile_b) = p.checker_tiles();
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            window.paint_quad(fill(bounds, tile_a));
            let cell = px(10.0);
            let cols = (f32::from(bounds.size.width) / 10.0)
                .ceil()
                .clamp(0.0, 256.0) as usize;
            let rows = (f32::from(bounds.size.height) / 10.0)
                .ceil()
                .clamp(0.0, 256.0) as usize;
            for r in 0..rows {
                let y = bounds.origin.y + cell * r as f32;
                let h = cell.min((bounds.origin.y + bounds.size.height - y).max(px(0.0)));
                let start_c = r % 2;
                let mut c = start_c;
                while c < cols {
                    let x = bounds.origin.x + cell * c as f32;
                    let w = cell.min((bounds.origin.x + bounds.size.width - x).max(px(0.0)));
                    window.paint_quad(fill(gpui::Bounds::new(point(x, y), size(w, h)), tile_b));
                    c += 2;
                }
            }
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

pub(super) struct ImageTabView {
    path_bar: Entity<PathBar>,
    state: Entity<WorkbenchState>,
    project_id: String,
    resource: ResourceRef,
    format: ImageFormat,
    load_task: Option<Task<()>>,
    git_revision: u64,
    disk_stat: Option<DiskFileStat>,
    image: Option<Arc<RenderImage>>,
    meta: (usize, Option<(u32, u32)>),
    error: Option<String>,
    zoom: Option<f32>,
    checkerboard: bool,
}

impl ImageTabView {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        project_id: String,
        resource: ResourceRef,
        format: ImageFormat,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.on_release(|this, cx| {
            if let Some(old) = this.image.take() {
                drop_render_image(old, cx);
            }
        })
        .detach();
        let path_bar =
            cx.new(|_| PathBar::new(state.clone(), project_id.clone(), resource.clone()));
        let git_revision = state.read(cx).git_revision;
        let mut view = Self {
            path_bar,
            state,
            project_id,
            resource,
            format,
            load_task: None,
            git_revision,
            disk_stat: None,
            image: None,
            meta: (0, None),
            error: None,
            zoom: None,
            checkerboard: true,
        };
        view.spawn_load(cx);
        view
    }

    fn replace_image(&mut self, next: Option<Arc<RenderImage>>, cx: &mut Context<Self>) {
        if let Some(old) = std::mem::replace(&mut self.image, next) {
            drop_render_image(old, cx);
        }
    }

    pub(super) fn clear_image(&mut self, cx: &mut Context<Self>) {
        self.load_task = None;
        self.replace_image(None, cx);
    }

    /// Estimated live memory for the decoded GPU/CPU image buffer (`w * h * 4`, `#1405`).
    pub(super) fn estimated_bytes(&self) -> usize {
        if self.image.is_none() {
            return 0;
        }
        self.meta.1.map_or(self.meta.0, |(w, h)| {
            (w as usize)
                .saturating_mul(h as usize)
                .saturating_mul(4)
                .max(self.meta.0)
        })
    }

    pub(super) fn has_active_job(&self) -> bool {
        self.load_task.is_some()
    }

    fn follow_disk(&mut self, cx: &mut Context<Self>) {
        let revision = self.state.read(cx).git_revision;
        if std::mem::replace(&mut self.git_revision, revision) != revision {
            let is_empty = self.image.is_none() && self.error.is_none();
            self.load_if(is_empty, cx);
        }
    }

    fn spawn_load(&mut self, cx: &mut Context<Self>) {
        self.load_if(true, cx);
    }

    fn load_if(&mut self, is_asked: bool, cx: &mut Context<Self>) {
        let runtime = self.state.read(cx).runtime.clone();
        let svg_renderer = cx.svg_renderer();
        let (pid, res, format) = (self.project_id.clone(), self.resource.clone(), self.format);
        let shown_stat = self.disk_stat;
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let out = cx
                .background_executor()
                .spawn(async move {
                    let stat = runtime.stat_editor_file_on_disk(&pid, &res).ok().flatten();
                    let image = (is_asked || stat != shown_stat).then(|| {
                        runtime
                            .read_image_file(&pid, &res)
                            .map_err(|e| e.public_message())
                            .and_then(|b| decode_render_image(format, b, svg_renderer))
                    });
                    (stat, image)
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.load_task = None;
                let (stat, Some(out)) = out else {
                    return;
                };
                v.disk_stat = stat;
                let (img, len, dims, err) = match out {
                    Ok((img, len, dims)) => (Some(img), len, dims, None),
                    Err(err) => (None, 0, None, Some(err)),
                };
                v.replace_image(img, cx);
                (v.meta, v.error) = ((len, dims), err);
                cx.notify();
            });
        }));
    }

    fn set_zoom(&mut self, next: Option<f32>, cx: &mut Context<Self>) {
        self.zoom = next.map(|z| z.clamp(0.25, 4.0));
        cx.notify();
    }

    fn scale_zoom(&mut self, factor: f32, cx: &mut Context<Self>) {
        self.set_zoom(Some(self.zoom.unwrap_or(1.0) * factor), cx);
    }

    fn render_toolbar(&self, p: SagePalette, cx: &Context<Self>) -> AnyElement {
        let at = |z: f32| self.zoom.is_some_and(|v| (v - z).abs() < 0.01);
        let (is_100, is_200) = (at(1.0), at(2.0));
        let pct = self.zoom.filter(|_| !is_100 && !is_200);
        let pct = pct.map(|z| format!("{}%", (z * 100.0).round() as u32));
        let (bytes, dimensions) = self.meta;
        let meta = image_facts(bytes, dimensions);
        let btn = |lbl, on, f: fn(&mut Self, &mut Context<Self>)| pill(lbl, on, p, cx, f);
        let pills = segmented_bar(p).flex_nowrap();
        let p_fit = btn("Fit", self.zoom.is_none(), |t, cx| t.set_zoom(None, cx));
        let p_100 = btn("100%", is_100, |t, cx| t.set_zoom(Some(1.0), cx));
        let p_200 = btn("200%", is_200, |t, cx| t.set_zoom(Some(2.0), cx));
        let pills = pills.child(p_fit).child(p_100).child(p_200);
        let fmt = image_format_label(self.format);
        let badge = div().px_1p5().rounded(px(4.0)).bg(p.row_selected);
        let badge = badge.text_xs().text_color(p.text_secondary).child(fmt);
        let left = h_flex().flex_1().min_w_0().gap_2().child(badge);
        let left = left.when(!meta.is_empty(), |d| {
            d.child(muted(meta, p).min_w_0().truncate())
        });
        let zoom_out = btn("−", false, |t, cx| t.scale_zoom(0.8, cx));
        let zoom_in = btn("+", false, |t, cx| t.scale_zoom(1.25, cx));
        let grid = btn("Grid", self.checkerboard, |t, cx| {
            t.checkerboard = !t.checkerboard;
            cx.notify();
        });
        let reload = btn("Reload", false, Self::spawn_load);
        let right = h_flex().gap_1p5().flex_shrink_0();
        let right = right.when_some(pct, |d, s| d.child(muted(s, p)));
        let right = right.child(zoom_out).child(pills).child(zoom_in);
        let right = right.child(grid).child(reload);
        let bar = h_flex().h(px(38.0)).px_3().justify_between().gap_2();
        let bar = bar.bg(p.subcard).border_b_1().border_color(p.hairline);
        bar.child(left).child(right).into_any_element()
    }
}

impl Render for ImageTabView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_disk(cx);
        let p = self.state.read(cx).palette();
        let eid = cx.entity_id();
        let body: AnyElement = if let Some(err) = &self.error {
            error_card(p, format!("Could not load image: {err}"))
        } else if let Some(image) = &self.image {
            let preview = img(ImageSource::Render(image.clone()))
                .id(("img-preview", eid))
                .object_fit(ObjectFit::Contain)
                .with_fallback(move || error_card(p, "Could not decode image."));
            if let Some(zoom) = self.zoom {
                let (bw, bh) = self.meta.1.unwrap_or((512, 512));
                let (w, h) = ((bw as f32 * zoom).max(1.0), (bh as f32 * zoom).max(1.0));
                let scaled = preview.flex_shrink_0().w(px(w)).h(px(h));
                let wrap = h_flex().min_w_full().min_h_full().p_6();
                let wrap = wrap.justify_center().child(scaled);
                let scroll = div().id(("img-scroll", eid)).size_full();
                scroll.overflow_scrollbar().child(wrap).into_any_element()
            } else {
                let wrap = h_flex().size_full().p_6().justify_center();
                wrap.child(preview.size_full()).into_any_element()
            }
        } else {
            div().size_full().into_any_element()
        };
        let vp = div().flex_1().min_h_0().relative();
        let bg = self.checkerboard.then(|| render_checkerboard_backdrop(p));
        let vp = vp.overflow_hidden().bg(p.window).children(bg);
        let root = v_flex().size_full().overflow_hidden();
        root.child(self.path_bar.clone())
            .child(self.render_toolbar(p, cx))
            .child(vp.child(div().relative().size_full().child(body)))
    }
}

fn muted(txt: String, p: SagePalette) -> gpui::Div {
    div()
        .text_size(ui_px(12.0))
        .text_color(p.text_muted)
        .child(txt)
}

fn error_card(p: SagePalette, words: impl Into<SharedString>) -> AnyElement {
    let card = div().max_w(px(460.0)).p_4().rounded_md();
    let card = card.bg(p.danger_surface).border_1().border_color(p.danger);
    let card = card.text_size(ui_px(12.0)).text_color(p.text_primary);
    let wrap = h_flex().size_full().p_6().justify_center();
    wrap.child(card.child(words.into())).into_any_element()
}

fn pill(
    label: &'static str,
    active: bool,
    p: SagePalette,
    cx: &Context<ImageTabView>,
    on_click: fn(&mut ImageTabView, &mut Context<ImageTabView>),
) -> gpui::Stateful<gpui::Div> {
    let id = format!("img-{label}-{}", cx.entity_id());
    let click = cx.listener(move |t, _, _, cx| on_click(t, cx));
    segment_pill(id, label, None, active, SegmentSize::Compact, p, click)
}
