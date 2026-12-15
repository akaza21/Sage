//! Native GPU image preview tab (`ImageTabView`) and shared format/header helpers.

use std::path::Path;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Entity, Image, ImageFormat, ImageSource, ObjectFit, RenderImage,
    SvgRenderer, Task, Window, div, hsla, img, prelude::*, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{StyledExt as _, h_flex, v_flex};
use sage_domain::resource::ResourceRef;

use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::code_tab_bar::file_basename;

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

pub(crate) fn image_dimensions(format: ImageFormat, b: &[u8]) -> Option<(u32, u32)> {
    match format {
        ImageFormat::Svg => parse_svg_dims(b),
        ImageFormat::Png if b.len() >= 24 && b.starts_with(b"\x89PNG\r\n\x1a\n") => {
            let w = u32::from_be_bytes([b[16], b[17], b[18], b[19]]);
            let h = u32::from_be_bytes([b[20], b[21], b[22], b[23]]);
            (w > 0 && h > 0).then_some((w, h))
        }
        ImageFormat::Gif
            if b.len() >= 10 && (b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a")) =>
        {
            let w = u32::from(u16::from_le_bytes([b[6], b[7]]));
            let h = u32::from(u16::from_le_bytes([b[8], b[9]]));
            (w > 0 && h > 0).then_some((w, h))
        }
        ImageFormat::Jpeg if b.len() >= 4 && b[0] == 0xFF && b[1] == 0xD8 => parse_jpeg_dims(b),
        ImageFormat::Webp if b.len() >= 30 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" => {
            parse_webp_dims(b)
        }
        _ => None,
    }
}

fn parse_jpeg_dims(b: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2usize;
    while i + 9 <= b.len() && b[i] == 0xFF {
        while b.get(i) == Some(&0xFF) {
            i += 1;
        }
        let marker = *b.get(i)?;
        i += 1;
        if matches!(marker, 0xD8 | 0xD9 | 0x01 | 0xD0..=0xD7) {
            continue;
        }
        let seg_len = usize::from(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]));
        if seg_len < 2 || i + seg_len > b.len() {
            return None;
        }
        if matches!(marker, 0xC0..=0xC3) && seg_len >= 7 {
            let h = u32::from(u16::from_be_bytes([b[i + 3], b[i + 4]]));
            let w = u32::from(u16::from_be_bytes([b[i + 5], b[i + 6]]));
            return (w > 0 && h > 0).then_some((w, h));
        }
        i += seg_len;
    }
    None
}

fn parse_webp_dims(b: &[u8]) -> Option<(u32, u32)> {
    match &b[12..16] {
        b"VP8X" if b.len() >= 30 => {
            let w = 1 + u32::from_le_bytes([b[24], b[25], b[26], 0]);
            let h = 1 + u32::from_le_bytes([b[27], b[28], b[29], 0]);
            Some((w, h))
        }
        b"VP8 " if b.len() >= 30 => {
            let w = u32::from(u16::from_le_bytes([b[26], b[27]]) & 0x3FFF);
            let h = u32::from(u16::from_le_bytes([b[28], b[29]]) & 0x3FFF);
            (w > 0 && h > 0).then_some((w, h))
        }
        b"VP8L" if b.len() >= 25 => {
            let bits = u32::from_le_bytes([b[21], b[22], b[23], b[24]]);
            Some(((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1))
        }
        _ => None,
    }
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

fn parse_svg_dims(b: &[u8]) -> Option<(u32, u32)> {
    let mut s = std::str::from_utf8(b).ok()?;
    let tag = loop {
        let r = &s[s.find('<')?..];
        let h = r.as_bytes();
        if let Some(c) = r.strip_prefix("<!--") {
            s = &c[c.find("-->")? + 3..];
        } else if h.len() >= 5
            && h[..4].eq_ignore_ascii_case(b"<svg")
            && (h[4].is_ascii_whitespace() || matches!(h[4], b'>' | b'/'))
        {
            break &r[4..r.find('>')?];
        } else {
            s = &r[1..];
        }
    };
    let fin = |v: &str| v.trim().parse::<f64>().ok().filter(|n| n.is_finite());
    let num = |v: &str| {
        fin(v)
            .filter(|&n| n > 0.0 && n <= u32::MAX as f64)
            .map(|n| n.round().max(1.0) as u32)
    };
    let (mut w_attr, mut h_attr, mut vb_attr) = (None, None, None);
    let mut t = tag;
    while let Some((lhs, rhs)) = t.split_once('=') {
        let sep = |c: char| c.is_ascii_whitespace() || c == '/';
        let k = lhs.trim_end().rsplit(sep).next().unwrap_or("");
        let r = rhs.trim_start();
        let Some(q @ ('"' | '\'')) = r.chars().next() else {
            t = r;
            continue;
        };
        let Some((v, tail)) = r[1..].split_once(q) else {
            break;
        };
        match k.to_ascii_lowercase().as_str() {
            "width" => w_attr = Some(v.trim()),
            "height" => h_attr = Some(v.trim()),
            "viewbox" => vb_attr = Some(v.trim()),
            _ => {}
        }
        t = tail;
    }
    let px = |v: &str| {
        let s = v.to_ascii_lowercase();
        num(s.strip_suffix("px").unwrap_or(&s))
    };
    if let (Some(w), Some(h)) = (w_attr.and_then(px), h_attr.and_then(px)) {
        return Some((w, h));
    }
    let mut it = vb_attr?
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|s| !s.is_empty());
    let _ = (fin(it.next()?)?, fin(it.next()?)?);
    let (w, h) = (num(it.next()?)?, num(it.next()?)?);
    it.next().is_none().then_some((w, h))
}

pub(crate) fn render_checkerboard_backdrop(p: SagePalette) -> AnyElement {
    let surface = if p.is_dark {
        hsla(0.0, 0.0, 1.0, 0.03)
    } else {
        hsla(0.67, 0.08, 0.12, 0.04)
    };
    div()
        .absolute()
        .inset_0()
        .bg(surface)
        .border_1()
        .border_color(p.hairline)
        .into_any_element()
}

pub(super) struct ImageTabView {
    state: Entity<WorkbenchState>,
    project_id: String,
    resource: ResourceRef,
    format: ImageFormat,
    load_task: Option<Task<()>>,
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
        let mut view = Self {
            state,
            project_id,
            resource,
            format,
            load_task: None,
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

    fn spawn_load(&mut self, cx: &mut Context<Self>) {
        let runtime = self.state.read(cx).runtime.clone();
        let svg_renderer = cx.svg_renderer();
        let (pid, res, format) = (self.project_id.clone(), self.resource.clone(), self.format);
        self.error = None;
        self.replace_image(None, cx);
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let out = cx
                .background_executor()
                .spawn(async move {
                    runtime
                        .read_image_file(&pid, &res)
                        .map_err(|e| e.to_string())
                        .and_then(|b| decode_render_image(format, b, svg_renderer))
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.load_task = None;
                let (img, len, dims, err) = match out {
                    Ok((img, len, dims)) => (Some(img), len, dims, None),
                    Err(err) => (None, 0, None, Some(err)),
                };
                v.replace_image(img, cx);
                (v.meta, v.error) = ((len, dims), err);
                cx.notify();
            });
        }));
        cx.notify();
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
        let meta = match self.meta {
            (n, Some((w, h))) if n > 0 => format!("{w} × {h} · {}", format_byte_size(n)),
            (_, Some((w, h))) => format!("{w} × {h}"),
            (n, None) if n > 0 => format_byte_size(n),
            _ => String::new(),
        };
        let btn = |lbl, on, f: fn(&mut Self, &mut Context<Self>)| pill(lbl, on, p, cx, f);
        let pills = h_flex().p(px(2.0)).gap(px(2.0)).rounded(px(6.0));
        let pills = pills.bg(p.card).border_1().border_color(p.hairline);
        let p_fit = btn("Fit", self.zoom.is_none(), |t, cx| t.set_zoom(None, cx));
        let p_100 = btn("100%", is_100, |t, cx| t.set_zoom(Some(1.0), cx));
        let p_200 = btn("200%", is_200, |t, cx| t.set_zoom(Some(2.0), cx));
        let pills = pills.child(p_fit).child(p_100).child(p_200);
        let name = div().text_xs().font_medium().truncate();
        let name = name.child(file_basename(&self.resource.relative_path).to_owned());
        let fmt = image_format_label(self.format);
        let badge = div().px_1p5().rounded(px(4.0)).bg(p.row_selected);
        let badge = badge.text_xs().text_color(p.text_secondary).child(fmt);
        let left = h_flex().flex_1().min_w_0().gap_2().child(name).child(badge);
        let left = left.when(!meta.is_empty(), |d| d.child(muted(meta, p)));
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
        let p = self.state.read(cx).palette();
        let eid = cx.entity_id();
        let body: AnyElement = if let Some(err) = &self.error {
            status_card(p, true, format!("Unable to load image: {err}"))
        } else if let Some(image) = &self.image {
            let preview = img(ImageSource::Render(image.clone()))
                .id(("img-preview", eid))
                .object_fit(ObjectFit::Contain)
                .with_fallback(move || status_card(p, true, "Unable to decode image.".into()));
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
            status_card(p, false, "Loading image…".into())
        };
        let vp = div().flex_1().min_h_0().relative();
        let bg = self.checkerboard.then(|| render_checkerboard_backdrop(p));
        let vp = vp.overflow_hidden().bg(p.window).children(bg);
        let root = v_flex().size_full().overflow_hidden();
        root.child(self.render_toolbar(p, cx))
            .child(vp.child(div().relative().size_full().child(body)))
    }
}

fn muted(txt: String, p: SagePalette) -> gpui::Div {
    div().text_xs().text_color(p.text_muted).child(txt)
}

fn status_card(p: SagePalette, err: bool, msg: String) -> AnyElement {
    let inner = if err {
        let b = div().max_w(px(460.0)).p_4().rounded_md();
        let b = b.bg(p.danger_surface).border_1().border_color(p.danger);
        b.text_xs().text_color(p.text_primary).child(msg)
    } else {
        muted(msg, p)
    };
    let wrap = h_flex().size_full().p_6().justify_center();
    wrap.child(inner).into_any_element()
}

fn pill(
    label: &'static str,
    active: bool,
    p: SagePalette,
    cx: &Context<ImageTabView>,
    on_click: fn(&mut ImageTabView, &mut Context<ImageTabView>),
) -> gpui::Stateful<gpui::Div> {
    let d = h_flex().id((label, cx.entity_id())).h(px(22.0)).px_2();
    let d = d.rounded(px(5.0)).cursor_pointer().text_xs();
    let d = d.text_color(if active { p.text_primary } else { p.text_muted });
    let d = d.when(active, |d| d.bg(p.row_selected).font_medium());
    let d = d.when(!active, |d| d.hover(|h| h.bg(p.row_hover)));
    let click = cx.listener(move |t, _, _, cx| on_click(t, cx));
    d.on_click(click).child(label)
}
