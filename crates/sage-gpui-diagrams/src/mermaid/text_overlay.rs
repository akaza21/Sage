use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, Font, FontStyle, FontWeight, ImageSource, InteractiveElement as _,
    IntoElement as _, ObjectFit, ParentElement as _, Pixels, Point, Styled as _, StyledImage as _,
    TextAlign, TextRun, Window, canvas, div, img, point, prelude::FluentBuilder as _, px,
};

use super::normalize::DIAGRAM_NATURAL_FONT_PX;
use super::svg_safe::Rect;
use super::text_extract::{
    DiagramTextOverlay, DiagramTextRun, MAX_NATIVE_TEXT_RUNS, NATIVE_TEXT_MIN_CSS_PX, TextAnchor,
    TextBaseline,
};
use sage_gpui_core::theme::UI_FONT_FAMILY;

const CULL_MARGIN: Pixels = px(24.0);
const MIN_FONT: f32 = 1.0;

#[derive(Debug, Clone, Copy)]
pub struct ViewportImageCrop {
    pub rect: Rect,
    pub effective_scale: f32,
    pub scale_factor: f32,
    pub img_px: (i32, i32),
}

impl ViewportImageCrop {
    fn shown_at(&self) -> Rect {
        let (x, y, w, h) = self.rect;
        let dpr = self.scale_factor.clamp(1.0, 3.0);
        let side = |side: f32, pixels: i32| {
            let shown = (side * self.effective_scale).max(1.0);
            if pixels == (shown * dpr).round() as i32 {
                pixels as f32 / dpr
            } else {
                shown
            }
        };
        (
            x * self.effective_scale,
            y * self.effective_scale,
            side(w, self.img_px.0),
            side(h, self.img_px.1),
        )
    }
}

pub fn should_use_native_text_overlay(raw: bool, shown_scale: f32, run_count: usize) -> bool {
    !raw && (1..=MAX_NATIVE_TEXT_RUNS).contains(&run_count)
        && shown_scale * DIAGRAM_NATURAL_FONT_PX >= NATIVE_TEXT_MIN_CSS_PX
}

fn quarter_steps(font: f32) -> Option<f32> {
    (font >= MIN_FONT).then(|| (font * 4.0).floor() / 4.0)
}

fn shown_weight(weight: u16, bold_small_text: bool) -> FontWeight {
    let step = match weight {
        700.. => 3,
        600.. => 2,
        500.. => 1,
        _ => 0,
    };
    [
        FontWeight::NORMAL,
        FontWeight::MEDIUM,
        FontWeight::SEMIBOLD,
        FontWeight::BOLD,
        FontWeight::EXTRA_BOLD,
    ][step + usize::from(bold_small_text)]
}

pub(super) fn map_svg_point_to_box(
    (at_x, at_y): (f32, f32),
    (x, y, w, h): Rect,
    shown: Bounds<Pixels>,
) -> Point<Pixels> {
    shown.origin
        + point(
            shown.size.width * ((at_x - x) / w.max(1.0)),
            shown.size.height * ((at_y - y) / h.max(1.0)),
        )
}

fn paint_text_run(
    run: &DiagramTextRun,
    viewbox: Rect,
    shown: Bounds<Pixels>,
    bold_small_text: bool,
    window: &mut Window,
    cx: &mut App,
) -> Option<()> {
    let scale_y = f32::from(shown.size.height) / viewbox.3.max(1.0);
    let font_px = quarter_steps(run.font_size * scale_y)?;
    let at = map_svg_point_to_box((run.x, run.y), viewbox, shown);
    let left_of = |width: Pixels| match run.anchor {
        TextAnchor::Start => at.x,
        TextAnchor::Middle => at.x - width * 0.5,
        TextAnchor::End => at.x - width,
    };
    let guess = px((run.text.len() as f32 * font_px * 0.75).max(font_px * 2.0));
    let (left, half_line) = (left_of(guess), px(font_px * 1.5));
    let visible = window.content_mask().bounds.dilate(CULL_MARGIN);
    if left + guess < visible.left()
        || left > visible.right()
        || at.y + half_line < visible.top()
        || at.y - half_line > visible.bottom()
    {
        return None;
    }
    let text_run = TextRun {
        len: run.text.len(),
        font: Font {
            family: UI_FONT_FAMILY.into(),
            weight: shown_weight(run.font_weight, bold_small_text),
            style: if run.italic {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            },
            ..Font::default()
        },
        color: run.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shape = |font_px: f32, window: &Window| {
        let runs = std::slice::from_ref(&text_run);
        (window.text_system()).shape_line(run.text.clone(), px(font_px), runs, None)
    };
    let mut line = shape(font_px, window);
    if let Some(max_width) = run.max_width_svg {
        let max_width = (shown.size.width * (max_width / viewbox.2.max(1.0))).max(px(4.0));
        if line.width > max_width {
            let smaller = quarter_steps(font_px * (max_width / line.width))?;
            if smaller < font_px {
                line = shape(smaller, window);
            }
        }
    }
    let height = line.ascent + line.descent;
    let top = match run.baseline {
        TextBaseline::Alphabetic => at.y - line.ascent,
        TextBaseline::Middle | TextBaseline::Central => at.y - height * 0.5,
        TextBaseline::Hanging => at.y,
    };
    let origin = point(left_of(line.width), top);
    line.paint(
        origin,
        height.max(px(1.0)),
        TextAlign::Left,
        None,
        window,
        cx,
    )
    .ok()
}

pub fn render_image_with_optional_overlay(
    debug_id: String,
    src: ImageSource,
    (display_w, display_h): (f32, f32),
    crop: Option<ViewportImageCrop>,
    overlay: Option<(Arc<DiagramTextOverlay>, bool)>,
) -> AnyElement {
    let (x, y, w, h) = crop.map_or((0.0, 0.0, display_w, display_h), |crop| crop.shown_at());
    let picture = img(src)
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(w))
        .h(px(h))
        .object_fit(ObjectFit::Contain);
    let text_id = format!("{debug_id}-native-text");
    div()
        .debug_selector(|| debug_id)
        .relative()
        .w(px(display_w))
        .h(px(display_h))
        .flex_shrink_0()
        .child(picture)
        .when_some(overlay, |shown, (text, bold_small_text)| {
            let paint = move |at: Bounds<Pixels>, (): (), window: &mut Window, cx: &mut App| {
                if at.size.width > px(0.5) && at.size.height > px(0.5) {
                    for run in &text.runs {
                        paint_text_run(run, text.viewbox, at, bold_small_text, window, cx);
                    }
                }
            };
            let text = canvas(|_, _, _| {}, paint).size_full();
            let layer = div().debug_selector(|| text_id).absolute().inset_0();
            shown.child(layer.child(text))
        })
        .into_any_element()
}
