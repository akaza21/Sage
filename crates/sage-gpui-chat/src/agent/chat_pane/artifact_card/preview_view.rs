//! Native GPUI compact preview body renderer for inline chat artifact cards.

use std::cell::Cell;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::rc::Rc;

use gpui::{
    AnyElement, App, FontWeight, ImageSource, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, RenderOnce, SharedString, Styled as _, StyledImage as _, Window, canvas,
    div, img, prelude::FluentBuilder as _, px,
};
use gpui_component::{h_flex, v_flex};

use super::super::decode_data_url_image;
use super::super::turn_ctx::TurnRenderCtx;
use super::preview::ArtifactCardPreview;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{MONO_FONT_FAMILY, SagePalette};
use sage_gpui_core::ui::words;
use sage_gpui_diagrams::mermaid::{
    DiagramEntryState, DiagramRasterSpec, cached_diagram, render_image_with_optional_overlay,
};

pub(super) fn render_card_preview(
    item_id: &str,
    preview: &ArtifactCardPreview,
    ctx: &TurnRenderCtx<'_>,
) -> AnyElement {
    let p = *ctx.palette;
    match preview {
        ArtifactCardPreview::Widget { kpis, bars, tags } => {
            render_widget_preview(item_id, kpis, bars, tags, p)
        }
        ArtifactCardPreview::Csv {
            rows,
            cols,
            headers,
            sample_rows,
        } => render_csv_preview(item_id, *rows, *cols, headers, sample_rows, p),
        ArtifactCardPreview::Snippet {
            lines,
            meta,
            is_code,
        } => render_snippet_preview(item_id, lines, meta.as_deref(), *is_code, p),
        ArtifactCardPreview::Diagram {
            source,
            is_svg,
            diagram_kind,
        } => InlineDiagramThumb {
            id: item_id.to_owned(),
            source: source.clone(),
            is_svg: *is_svg,
            diagram_kind: diagram_kind.clone(),
            narrow_pane: ctx.narrow_pane,
            state: ctx.pane_ref.state.clone(),
            p,
        }
        .into_any_element(),
        ArtifactCardPreview::Image { data_url } => InlineImageThumb {
            id: item_id.to_owned(),
            data_url: data_url.clone(),
            p,
        }
        .into_any_element(),
    }
}

fn render_widget_preview(
    item_id: &str,
    kpis: &[(String, String, Option<String>)],
    bars: &[(String, f64)],
    tags: &[String],
    p: SagePalette,
) -> AnyElement {
    let sel = format!("artifact-card-preview-widget-{item_id}");
    let kpi_strip = (!kpis.is_empty()).then(|| {
        h_flex()
            .w_full()
            .min_w_0()
            .gap(px(6.0))
            .children(kpis.iter().map(|(lbl, val, delta)| {
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .px(px(8.0))
                    .py(px(5.0))
                    .gap(px(1.0))
                    .rounded(px(7.0))
                    .bg(p.card)
                    .border_1()
                    .border_color(p.hairline)
                    .child(words(10.0, p.text_muted, lbl.clone()).truncate())
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_baseline()
                            .justify_between()
                            .gap(px(4.0))
                            .child(
                                words(13.0, p.text_primary, val.clone())
                                    .font_weight(FontWeight::BOLD)
                                    .truncate(),
                            )
                            .children(delta.as_ref().map(|d| {
                                let c = if d.trim_start().starts_with('-') {
                                    p.danger
                                } else {
                                    p.success
                                };
                                words(9.5, c, d.clone()).flex_shrink_0()
                            })),
                    )
            }))
    });
    let mini_bars = (!bars.is_empty()).then(|| {
        let max_v = bars.iter().map(|(_, v)| *v).fold(1.0_f64, f64::max);
        h_flex()
            .w_full()
            .h(px(34.0))
            .px(px(8.0))
            .py(px(4.0))
            .gap(px(4.0))
            .items_end()
            .rounded(px(7.0))
            .bg(p.card)
            .border_1()
            .border_color(p.hairline)
            .children(bars.iter().enumerate().map(|(i, (_, v))| {
                let h = ((*v / max_v) as f32 * 24.0).clamp(3.0, 24.0);
                let fill = if i + 1 == bars.len() && bars.len() >= 4 {
                    p.accent
                } else {
                    p.accent.opacity(0.72)
                };
                div().flex_1().h(px(h)).rounded_t(px(2.5)).bg(fill)
            }))
    });
    let tag_row = (!tags.is_empty()).then(|| {
        h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(4.0))
            .children(tags.iter().map(|t| {
                words(10.0, p.accent_text, t.clone())
                    .px(px(6.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(p.accent_surface)
                    .font_weight(FontWeight::MEDIUM)
            }))
    });
    v_flex()
        .debug_selector(move || sel)
        .w_full()
        .min_w_0()
        .gap(px(6.0))
        .children(kpi_strip)
        .children(mini_bars)
        .children(tag_row)
        .into_any_element()
}

fn render_csv_preview(
    item_id: &str,
    rows: Option<usize>,
    cols: usize,
    headers: &[String],
    sample_rows: &[Vec<String>],
    p: SagePalette,
) -> AnyElement {
    let sel = format!("artifact-card-preview-csv-{item_id}");
    let head = h_flex()
        .w_full()
        .bg(p.fill_soft)
        .border_b_1()
        .border_color(p.hairline)
        .children(headers.iter().map(|h| {
            words(10.0, p.text_secondary, h.clone())
                .flex_1()
                .min_w_0()
                .px(px(6.0))
                .py(px(3.0))
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
        }));
    let body = sample_rows.iter().map(|r| {
        h_flex()
            .w_full()
            .border_b_1()
            .border_color(p.hairline)
            .children(r.iter().map(|c| {
                words(10.5, p.text_body, c.clone())
                    .flex_1()
                    .min_w_0()
                    .px(px(6.0))
                    .py(px(2.5))
                    .font_family(MONO_FONT_FAMILY)
                    .truncate()
            }))
    });
    let summary = match rows {
        Some(n) => format!("{n} rows · {cols} cols"),
        None => format!("{cols} cols"),
    };
    v_flex()
        .debug_selector(move || sel)
        .w_full()
        .min_w_0()
        .rounded(px(7.0))
        .bg(p.card)
        .border_1()
        .border_color(p.hairline)
        .overflow_hidden()
        .child(head)
        .children(body)
        .child(words(10.0, p.text_muted, summary).px(px(6.0)).py(px(3.0)))
        .into_any_element()
}

fn render_snippet_preview(
    item_id: &str,
    lines: &[String],
    meta: Option<&str>,
    is_code: bool,
    p: SagePalette,
) -> AnyElement {
    let sel = format!("artifact-card-preview-snippet-{item_id}");
    v_flex()
        .debug_selector(move || sel)
        .w_full()
        .min_w_0()
        .px(px(8.0))
        .py(px(6.0))
        .gap(px(2.0))
        .rounded(px(7.0))
        .bg(p.card)
        .border_1()
        .border_color(p.hairline)
        .children(lines.iter().map(|line| {
            words(
                if is_code { 10.5 } else { 11.0 },
                if is_code {
                    p.text_secondary
                } else {
                    p.text_muted
                },
                line.clone(),
            )
            .when(is_code, |d| d.font_family(MONO_FONT_FAMILY))
            .truncate()
        }))
        .children(meta.map(|m| words(10.0, p.text_dim, m.to_owned()).pt(px(2.0))))
        .into_any_element()
}

#[derive(IntoElement)]
struct InlineDiagramThumb {
    id: String,
    source: String,
    is_svg: bool,
    diagram_kind: String,
    narrow_pane: bool,
    state: gpui::Entity<WorkbenchState>,
    p: SagePalette,
}

impl RenderOnce for InlineDiagramThumb {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = self.p;
        let sel = format!("artifact-card-preview-diagram-{}", self.id);
        let fallback_w = if self.narrow_pane { 240.0 } else { 412.0 };
        let measured = window
            .use_keyed_state(
                SharedString::from(format!("card-diag-w-{}", self.id)),
                cx,
                |_, _| Rc::new(Cell::new(0.0_f32)),
            )
            .read(cx)
            .clone();
        let avail_w = match measured.get() {
            w if w > 24.0 => (w - 10.0).clamp(80.0, 412.0),
            _ => fallback_w,
        };
        let track_w = measured.clone();
        let width_tracker = canvas(
            move |bounds, window, _| {
                let next = f32::from(bounds.size.width);
                if next > 24.0 && (next - track_w.get()).abs() > 1.0 {
                    track_w.set(next);
                    window.refresh();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        let spec = DiagramRasterSpec {
            scale_factor: window.scale_factor(),
        };
        let entry = cached_diagram(&self.source, p.is_dark, self.is_svg, spec, &self.state, cx);
        let inner: AnyElement = match entry {
            DiagramEntryState::Ready(Ok(drawn)) => {
                let (max_w, max_h) = (avail_w, 96.0_f32);
                let scale = (max_w / drawn.width.max(1.0))
                    .min(max_h / drawn.height.max(1.0))
                    .min(1.0);
                let (w, h) = (
                    (drawn.width * scale).max(24.0),
                    (drawn.height * scale).max(24.0),
                );
                h_flex()
                    .w_full()
                    .justify_center()
                    .child(render_image_with_optional_overlay(
                        format!("artifact-card-diag-img-{}", self.id),
                        ImageSource::Render(drawn.render_image),
                        (w, h),
                        None,
                        drawn.text_overlay.map(|ov| (ov, scale < 0.7)),
                    ))
                    .into_any_element()
            }
            _ => h_flex()
                .w_full()
                .h(px(44.0))
                .justify_center()
                .child(words(
                    11.0,
                    p.text_muted,
                    format!("{} diagram preview", self.diagram_kind),
                ))
                .into_any_element(),
        };
        div()
            .debug_selector(move || sel)
            .relative()
            .w_full()
            .rounded(px(7.0))
            .p(px(4.0))
            .bg(p.window)
            .border_1()
            .border_color(p.hairline)
            .overflow_hidden()
            .child(width_tracker)
            .child(inner)
    }
}

#[derive(IntoElement)]
struct InlineImageThumb {
    id: String,
    data_url: String,
    p: SagePalette,
}

impl RenderOnce for InlineImageThumb {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = self.p;
        let sel = format!("artifact-card-preview-image-{}", self.id);
        let mut h = DefaultHasher::new();
        self.data_url.hash(&mut h);
        let key = SharedString::from(format!("card-img-{}-{}", self.id, h.finish()));
        let decoded = window.use_keyed_state(key, cx, |_, _| decode_data_url_image(&self.data_url));
        let picture = decoded.read(cx).clone();
        div()
            .debug_selector(move || sel)
            .w_full()
            .rounded(px(7.0))
            .p(px(4.0))
            .bg(p.window)
            .border_1()
            .border_color(p.hairline)
            .overflow_hidden()
            .child(match picture {
                Some(image) => img(image)
                    .w_full()
                    .h(px(92.0))
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
                None => h_flex()
                    .w_full()
                    .h(px(40.0))
                    .justify_center()
                    .child(words(11.0, p.text_muted, "Image preview"))
                    .into_any_element(),
            })
    }
}
