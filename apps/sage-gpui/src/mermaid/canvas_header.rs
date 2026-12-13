//! Header toolbar (`Diagram | Source` toggle, Copy, Export SVG/PNG, Expand, Open in Artifacts)
//! for `DiagramCanvas`.

use std::sync::Arc;

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{IconName, Sizable as _, h_flex};

use super::card::{EntryState, copy_toast};
use super::export::{export_diagram_png, export_diagram_svg};
use super::highlight::HighlightedLine;
use crate::state::{LightboxImageItem, PendingArtifactFocus, WorkbenchState};
use crate::theme::SagePalette;

const INLINE_CANVAS_H: f32 = 360.0;
const ARTIFACT_CANVAS_H: f32 = 480.0;

/// Active presentation mode for `DiagramCanvas`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiagramMode {
    #[default]
    Diagram,
    Source,
}

/// Configuration for rendering a reusable `DiagramCanvas`.
#[derive(Debug, Clone)]
pub struct DiagramCanvasOptions {
    pub id: String,
    pub source: String,
    pub is_raw_svg: bool,
    pub show_open_in_artifacts: bool,
    pub show_expand: bool,
    pub canvas_height_px: f32,
    pub suggested_stem: String,
}

impl DiagramCanvasOptions {
    pub fn inline_chat(id: impl Into<String>, source: &str, is_raw_svg: bool) -> Self {
        Self {
            id: id.into(),
            source: source.to_owned(),
            is_raw_svg,
            show_open_in_artifacts: true,
            show_expand: true,
            canvas_height_px: INLINE_CANVAS_H,
            suggested_stem: if is_raw_svg {
                "svg-diagram"
            } else {
                "mermaid-diagram"
            }
            .into(),
        }
    }

    pub fn artifact_pane(
        id: impl Into<String>,
        source: &str,
        is_raw_svg: bool,
        title: &str,
    ) -> Self {
        let stem = if title.trim().is_empty() {
            if is_raw_svg {
                "svg-diagram"
            } else {
                "mermaid-diagram"
            }
        } else {
            title
        };
        Self {
            id: id.into(),
            source: source.to_owned(),
            is_raw_svg,
            show_open_in_artifacts: false,
            show_expand: true,
            canvas_height_px: ARTIFACT_CANVAS_H,
            suggested_stem: stem.to_owned(),
        }
    }
}

/// Window-scoped mode & cached syntax-highlighted source for one `DiagramCanvas`.
#[derive(Default)]
pub struct DiagramCanvasState {
    pub mode: DiagramMode,
    pub(super) cached_source: Option<(u64, bool, Arc<Vec<HighlightedLine>>, usize)>,
}

#[expect(
    clippy::too_many_arguments,
    reason = "renders diagram canvas header from borrowed options, cache state, and GPUI handles"
)]
pub(super) fn render_canvas_header(
    opts: &DiagramCanvasOptions,
    badge: &'static str,
    kind_label: &'static str,
    mode: DiagramMode,
    rendered: &EntryState,
    cs: &Entity<DiagramCanvasState>,
    wb: &Entity<WorkbenchState>,
    p: SagePalette,
) -> AnyElement {
    let (id, raw) = (&opts.id, opts.is_raw_svg);
    let mode_toggle = h_flex()
        .p(px(2.0))
        .gap(px(2.0))
        .rounded(px(6.0))
        .bg(p.card)
        .border_1()
        .border_color(p.hairline)
        .child(mode_pill(
            format!("{id}-m-d"),
            "Diagram",
            mode == DiagramMode::Diagram,
            DiagramMode::Diagram,
            cs.clone(),
            p,
        ))
        .child(mode_pill(
            format!("{id}-m-s"),
            "Source",
            mode == DiagramMode::Source,
            DiagramMode::Source,
            cs.clone(),
            p,
        ));
    let left = h_flex()
        .gap(px(8.0))
        .items_center()
        .min_w_0()
        .child(
            h_flex()
                .gap(px(5.0))
                .items_center()
                .flex_shrink_0()
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.accent_text)
                        .child(badge),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(p.text_muted)
                        .child(kind_label),
                ),
        )
        .child(mode_toggle);

    let (copy_src, copy_wb) = (opts.source.clone(), wb.clone());
    let toast = if raw {
        "Copied SVG source"
    } else {
        "Copied Mermaid source"
    };
    let copy_btn = Button::new(SharedString::from(format!("{id}-copy")))
        .xsmall()
        .ghost()
        .compact()
        .icon(IconName::Copy)
        .tooltip("Copy source")
        .on_click(move |_, _, cx| copy_toast(copy_src.clone(), toast, copy_wb.clone(), cx));

    let (svg_src, svg_stem, svg_wb, dark) = (
        opts.source.clone(),
        opts.suggested_stem.clone(),
        wb.clone(),
        p.is_dark,
    );
    let svg_btn = Button::new(SharedString::from(format!("{id}-svg")))
        .xsmall()
        .ghost()
        .label("SVG")
        .tooltip("Export sanitized SVG")
        .on_click(move |_, _, cx| {
            export_diagram_svg(svg_src.clone(), raw, dark, &svg_stem, svg_wb.clone(), cx);
        });

    let png_btn = match rendered {
        EntryState::Ready(Ok(e)) => {
            let (ri, stem, wb_p) = (
                e.render_image.clone(),
                opts.suggested_stem.clone(),
                wb.clone(),
            );
            Some(
                Button::new(SharedString::from(format!("{id}-png")))
                    .xsmall()
                    .ghost()
                    .label("PNG")
                    .tooltip("Export PNG")
                    .on_click(move |_, _, cx| {
                        export_diagram_png(ri.clone(), &stem, wb_p.clone(), cx);
                    }),
            )
        }
        _ => None,
    };
    let expand_btn = match rendered {
        EntryState::Ready(Ok(e)) if opts.show_expand => {
            let item = LightboxImageItem {
                label: format!("{badge} · {kind_label}"),
                caption: "Ctrl+Scroll to zoom · Drag to pan · Double-click to fit".to_owned(),
                data_url: None,
                resource: None,
                decoded: None,
                render_image: Some(e.render_image.clone()),
                diagram_source: Some(opts.source.clone()),
            };
            let wb_e = wb.clone();
            Some(
                Button::new(SharedString::from(format!("{id}-exp")))
                    .xsmall()
                    .ghost()
                    .compact()
                    .icon(IconName::Maximize)
                    .tooltip("Expand in Lightbox")
                    .on_click(move |_, _, cx| {
                        let it = item.clone();
                        wb_e.update(cx, |s, cx| s.open_lightbox(vec![it], 0, cx));
                    }),
            )
        }
        _ => None,
    };
    let art_btn = opts.show_open_in_artifacts.then(|| {
        let (wb_a, src) = (wb.clone(), opts.source.clone());
        Button::new(SharedString::from(format!("{id}-art")))
            .xsmall()
            .ghost()
            .label("Artifacts")
            .tooltip("Open in Artifacts pane")
            .on_click(move |_, _, cx| {
                let target = PendingArtifactFocus::DiagramSource(src.clone());
                wb_a.update(cx, |s, cx| s.open_artifact_in_right_pane(Some(target), cx));
            })
    });

    let actions = h_flex()
        .gap(px(2.0))
        .items_center()
        .flex_shrink_0()
        .child(copy_btn)
        .child(svg_btn)
        .when_some(png_btn, |r, b| r.child(b))
        .when_some(expand_btn, |r, b| r.child(b))
        .when_some(art_btn, |r, b| r.child(b));

    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .px(px(10.0))
        .py(px(6.0))
        .border_b_1()
        .border_color(p.hairline)
        .child(left)
        .child(actions)
        .into_any_element()
}

fn mode_pill(
    id: String,
    label: &'static str,
    active: bool,
    target: DiagramMode,
    cs: Entity<DiagramCanvasState>,
    p: SagePalette,
) -> AnyElement {
    h_flex()
        .id(SharedString::from(id))
        .h(px(20.0))
        .px(px(7.0))
        .items_center()
        .rounded(px(4.0))
        .cursor_pointer()
        .text_size(px(11.0))
        .text_color(if active { p.text_primary } else { p.text_muted })
        .when(active, |d| {
            d.bg(p.row_selected).font_weight(FontWeight::MEDIUM)
        })
        .when(!active, |d| d.hover(|h| h.bg(p.row_hover)))
        .on_click(move |_, _, cx| {
            cs.update(cx, |s, cx| {
                s.mode = target;
                cx.notify();
            });
        })
        .child(label)
        .into_any_element()
}
