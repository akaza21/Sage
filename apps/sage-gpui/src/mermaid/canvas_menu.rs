//! Shared `popover.rs` diagram/media `…` dropdown (`Copy as code`, `Download image` [PNG / SVG],
//! optional `Show code` / `Show diagram`, optional `Open in Artifacts`) used by both inline
//! `DiagramCanvas` (diagram + code views) and the fullscreen Lightbox (`U5`).

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, Image, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderImage, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::IconName;

use super::canvas_header::{DiagramCanvasOptions, DiagramCanvasState, DiagramMode};
use super::card::{DiagramEntryState, copy_toast};
use super::export::{
    export_diagram_png, export_diagram_png_from_source, export_diagram_svg, export_raw_bytes,
};
use crate::popover::{
    BoundsCell, PopoverPlacement, anchor_from_button_bounds, clamp_popover_rect, popover_menu_row,
    popover_surface, render_anchored_popover,
};
use crate::state::{PendingArtifactFocus, RightPaneLens, WorkbenchState};
use crate::theme::SagePalette;

const MENU_WIDTH_PX: f32 = 224.0;

pub(super) struct DiagramMenuCtx<'a> {
    pub opts: &'a DiagramCanvasOptions,
    pub mode: DiagramMode,
    pub rendered: &'a DiagramEntryState,
    pub cs: &'a Entity<DiagramCanvasState>,
    pub wb: &'a Entity<WorkbenchState>,
    pub palette: SagePalette,
}

pub(crate) enum DiagramDownloadKind {
    Diagram {
        source: String,
        is_raw_svg: bool,
        stem: String,
        cached_png: Option<Arc<RenderImage>>,
    },
    RenderImage {
        image: Arc<RenderImage>,
        stem: String,
    },
    EncodedImage {
        image: Arc<Image>,
        stem: String,
    },
    None,
}

/// Shared menu specification for both inline `DiagramCanvas` and fullscreen `Lightbox` `…` menus.
pub(crate) struct DiagramActionsMenuSpec {
    pub menu_id: SharedString,
    pub id_prefix: String,
    pub container_bounds: BoundsCell,
    pub button_bounds: BoundsCell,
    pub copy_label: &'static str,
    pub copy_payload: String,
    pub copy_toast_msg: &'static str,
    pub download: DiagramDownloadKind,
    pub mode_toggle: Option<(&'static str, Rc<dyn Fn(&mut App)>)>,
    pub artifacts_source: Option<(String, bool)>,
    pub wb: Entity<WorkbenchState>,
    pub palette: SagePalette,
    pub on_close: Rc<dyn Fn(&mut App)>,
    pub on_dismiss: Box<dyn Fn(&mut App) -> bool>,
}

/// Shared `"Download image"` menu row with both `PNG` and `SVG` pills (works identically in
/// Diagram view, Code view, and Lightbox, rasterizing on demand when no cached image is present).
fn render_diagram_download_row(
    id_prefix: &str,
    source: String,
    raw: bool,
    stem: String,
    cached_png: Option<Arc<RenderImage>>,
    scale: f32,
    wb: Entity<WorkbenchState>,
    p: SagePalette,
    on_close: Rc<dyn Fn(&mut App)>,
) -> gpui::Stateful<gpui::Div> {
    let dark = p.is_dark;
    let (dl_src, dl_stem, dl_wb, dl_close, dl_png) = (
        source.clone(),
        stem.clone(),
        wb.clone(),
        on_close.clone(),
        cached_png.clone(),
    );
    let (png_src, png_stem, png_wb, png_close, png_img) = (
        source.clone(),
        stem.clone(),
        wb.clone(),
        on_close.clone(),
        cached_png,
    );
    let (svg_src, svg_stem, svg_wb, svg_close) = (source, stem, wb, on_close);
    popover_menu_row(
        SharedString::from(format!("{id_prefix}-download")),
        Some(IconName::ArrowDown),
        "Download image",
        false,
        &p,
    )
    .on_click(move |_, _, cx| {
        dl_close(cx);
        if let Some(ri) = dl_png.clone() {
            export_diagram_png(ri, &dl_stem, dl_wb.clone(), cx);
        } else {
            export_diagram_png_from_source(
                dl_src.clone(),
                raw,
                dark,
                scale,
                &dl_stem,
                dl_wb.clone(),
                cx,
            );
        }
    })
    .child(
        format_pill(format!("{id_prefix}-dl-png"), "PNG", p).on_click(move |_, _, cx| {
            cx.stop_propagation();
            png_close(cx);
            if let Some(ri) = png_img.clone() {
                export_diagram_png(ri, &png_stem, png_wb.clone(), cx);
            } else {
                export_diagram_png_from_source(
                    png_src.clone(),
                    raw,
                    dark,
                    scale,
                    &png_stem,
                    png_wb.clone(),
                    cx,
                );
            }
        }),
    )
    .child(
        format_pill(format!("{id_prefix}-dl-svg"), "SVG", p).on_click(move |_, _, cx| {
            cx.stop_propagation();
            svg_close(cx);
            export_diagram_svg(svg_src.clone(), raw, dark, &svg_stem, svg_wb.clone(), cx);
        }),
    )
}

/// Renders one unified, anchored `…` actions popover shared by `DiagramCanvas` and `Lightbox`.
pub(crate) fn render_diagram_actions_menu(
    spec: DiagramActionsMenuSpec,
    window: &Window,
    cx: &mut App,
) -> AnyElement {
    let p = spec.palette;
    let container_origin = spec
        .container_bounds
        .get()
        .map(|b| (f32::from(b.origin.x), f32::from(b.origin.y)))
        .unwrap_or((0.0, 0.0));
    let anchor = anchor_from_button_bounds(&spec.button_bounds, window.mouse_position());
    let mut rows = 1usize;
    if !matches!(spec.download, DiagramDownloadKind::None) {
        rows += 1;
    }
    let has_lower = spec.mode_toggle.is_some() || spec.artifacts_source.is_some();
    if spec.mode_toggle.is_some() {
        rows += 1;
    }
    if spec.artifacts_source.is_some() {
        rows += 1;
    }
    let est_h = (rows as f32) * 32.0 + if has_lower { 18.0 } else { 10.0 };
    let vp = window.viewport_size();
    let pos = clamp_popover_rect(PopoverPlacement {
        anchor,
        width: MENU_WIDTH_PX,
        height: est_h,
        viewport_w: f32::from(vp.width),
        viewport_h: f32::from(vp.height),
        container_origin,
        min_left: 4.0,
        prefer_below: true,
        center_horizontally: false,
        gap_above: 4.0,
        gap_below: 4.0,
    });

    let (copy_payload, copy_msg, copy_wb, copy_close) = (
        spec.copy_payload,
        spec.copy_toast_msg,
        spec.wb.clone(),
        spec.on_close.clone(),
    );
    let copy_row = popover_menu_row(
        SharedString::from(format!("{}-copy", spec.id_prefix)),
        Some(IconName::Copy),
        spec.copy_label,
        false,
        &p,
    )
    .on_click(move |_, _, cx| {
        copy_close(cx);
        copy_toast(copy_payload.clone(), copy_msg, copy_wb.clone(), cx);
    });

    let download_row = match spec.download {
        DiagramDownloadKind::Diagram {
            source,
            is_raw_svg,
            stem,
            cached_png,
        } => Some(render_diagram_download_row(
            &spec.id_prefix,
            source,
            is_raw_svg,
            stem,
            cached_png,
            window.scale_factor(),
            spec.wb.clone(),
            p,
            spec.on_close.clone(),
        )),
        DiagramDownloadKind::RenderImage { image, stem } => {
            let (wb, close) = (spec.wb.clone(), spec.on_close.clone());
            Some(
                popover_menu_row(
                    SharedString::from(format!("{}-download", spec.id_prefix)),
                    Some(IconName::ArrowDown),
                    "Download image",
                    false,
                    &p,
                )
                .on_click(move |_, _, cx| {
                    close(cx);
                    export_diagram_png(image.clone(), &stem, wb.clone(), cx);
                }),
            )
        }
        DiagramDownloadKind::EncodedImage { image, stem } => {
            let (wb, close) = (spec.wb.clone(), spec.on_close.clone());
            Some(
                popover_menu_row(
                    SharedString::from(format!("{}-download", spec.id_prefix)),
                    Some(IconName::ArrowDown),
                    "Download image",
                    false,
                    &p,
                )
                .on_click(move |_, _, cx| {
                    close(cx);
                    let name = format!("{stem}.{}", image.format().extension());
                    export_raw_bytes(image.bytes().to_vec(), &name, "image", wb.clone(), cx);
                }),
            )
        }
        DiagramDownloadKind::None => None,
    };

    let mode_row = spec.mode_toggle.map(|(label, on_toggle)| {
        popover_menu_row(
            SharedString::from(format!("{}-code", spec.id_prefix)),
            Some(IconName::File),
            label,
            false,
            &p,
        )
        .on_click(move |_, _, cx| on_toggle(cx))
    });

    let art_row = spec.artifacts_source.map(|(src_a, close_lightbox)| {
        let (wb_a, close_a) = (spec.wb.clone(), spec.on_close.clone());
        popover_menu_row(
            SharedString::from(format!("{}-artifacts", spec.id_prefix)),
            Some(IconName::PanelRight),
            "Open in Artifacts",
            false,
            &p,
        )
        .on_click(move |_, _, cx| {
            close_a(cx);
            let target = PendingArtifactFocus::DiagramSource(src_a.clone());
            wb_a.update(cx, |s, cx| {
                if close_lightbox {
                    let _ = s.close_lightbox(cx);
                }
                s.open_artifact_in_right_pane(Some(target), cx);
                if close_lightbox {
                    s.open_right_pane_lens(RightPaneLens::Artifacts, cx);
                }
            });
        })
    });

    let card = popover_surface(&p)
        .w(px(MENU_WIDTH_PX))
        .p(px(4.0))
        .child(copy_row)
        .when_some(download_row, |c, r| c.child(r))
        .when(has_lower, |c| {
            c.child(div().h(px(1.0)).mx(px(6.0)).my(px(4.0)).bg(p.hairline))
        })
        .when_some(mode_row, |c, r| c.child(r))
        .when_some(art_row, |c, r| c.child(r))
        .into_any_element();

    let on_dismiss = spec.on_dismiss;
    render_anchored_popover(
        spec.menu_id,
        div().absolute().left(px(pos.left)).top(px(pos.top)),
        card,
        move |cx| on_dismiss(cx),
        cx,
    )
}

/// Renders the shared `popover.rs` dropdown anchored to an inline diagram's `…` button.
pub(super) fn render_diagram_more_popover(
    ctx: DiagramMenuCtx<'_>,
    window: &Window,
    cx: &mut App,
) -> AnyElement {
    let (opts, mode, rendered, cs, wb, p) = (
        ctx.opts,
        ctx.mode,
        ctx.rendered,
        ctx.cs,
        ctx.wb,
        ctx.palette,
    );
    let id = &opts.id;
    let raw = opts.is_raw_svg;
    let (container_bounds, button_bounds) = {
        let st = cs.read(cx);
        (st.bounds.clone(), st.more_btn_bounds.clone())
    };
    let png_image = match rendered {
        DiagramEntryState::Ready(Ok(e)) => Some(e.render_image.clone()),
        _ => None,
    };
    let next_mode = match mode {
        DiagramMode::Diagram => DiagramMode::Source,
        DiagramMode::Source => DiagramMode::Diagram,
    };
    let toggle_label = match mode {
        DiagramMode::Diagram => "Show code",
        DiagramMode::Source => "Show diagram",
    };
    let cs_close = cs.clone();
    let cs_mode = cs.clone();
    let cs_dismiss = cs.clone();
    render_diagram_actions_menu(
        DiagramActionsMenuSpec {
            menu_id: SharedString::from(format!("diag-more-menu-{id}")),
            id_prefix: format!("{id}-m"),
            container_bounds,
            button_bounds,
            copy_label: "Copy as code",
            copy_payload: opts.source.clone(),
            copy_toast_msg: if raw {
                "Copied SVG code"
            } else {
                "Copied Mermaid code"
            },
            download: DiagramDownloadKind::Diagram {
                source: opts.source.clone(),
                is_raw_svg: raw,
                stem: opts.suggested_stem.clone(),
                cached_png: png_image,
            },
            mode_toggle: Some((
                toggle_label,
                Rc::new(move |cx| {
                    cs_mode.update(cx, |s, cx| {
                        s.menu_open = false;
                        s.mode = next_mode;
                        cx.notify();
                    });
                }),
            )),
            artifacts_source: opts
                .show_open_in_artifacts
                .then(|| (opts.source.clone(), false)),
            wb: wb.clone(),
            palette: p,
            on_close: Rc::new(move |cx| close_menu(&cs_close, cx)),
            on_dismiss: Box::new(move |cx| {
                cs_dismiss.update(cx, |s, cx| {
                    if std::mem::take(&mut s.menu_open) {
                        cx.notify();
                        true
                    } else {
                        false
                    }
                })
            }),
        },
        window,
        cx,
    )
}

fn close_menu(cs: &Entity<DiagramCanvasState>, cx: &mut App) {
    cs.update(cx, |s, cx| {
        s.menu_open = false;
        cx.notify();
    });
}

pub(crate) fn format_pill(
    id: impl Into<SharedString>,
    label: &'static str,
    p: SagePalette,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .px(px(5.0))
        .py(px(1.0))
        .rounded(px(4.0))
        .bg(p.row_selected)
        .text_size(px(10.0))
        .text_color(p.text_secondary)
        .cursor_pointer()
        .hover(move |h| h.bg(p.row_pressed).text_color(p.text_primary))
        .child(label)
}
