//! Shared `popover.rs` dropdown (`Copy as code`, `Download image` [PNG / SVG],
//! `Show code`, `Open in Artifacts`) anchored to a diagram's top-right `…` button.

use gpui::{
    AnyElement, App, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::IconName;

use super::canvas_header::{DiagramCanvasOptions, DiagramCanvasState, DiagramMode};
use super::card::{DiagramEntryState, copy_toast};
use super::export::{export_diagram_png, export_diagram_png_from_source, export_diagram_svg};
use crate::popover::{
    PopoverPlacement, anchor_from_button_bounds, clamp_popover_rect, popover_menu_row,
    popover_surface, render_anchored_popover,
};
use crate::state::{PendingArtifactFocus, WorkbenchState};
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

pub(crate) struct DiagramDownloadRowSpec {
    pub id_prefix: String,
    pub source: String,
    pub is_raw_svg: bool,
    pub stem: String,
    pub cached_png: Option<std::sync::Arc<gpui::RenderImage>>,
    pub scale_factor: f32,
}

/// Shared `"Download image"` menu row with both `PNG` and `SVG` pills (works identically in
/// Diagram view, Code view, and Lightbox, rasterizing on demand when no cached image is present).
pub(crate) fn render_diagram_download_row(
    spec: DiagramDownloadRowSpec,
    wb: Entity<WorkbenchState>,
    p: SagePalette,
    on_close: std::rc::Rc<dyn Fn(&mut App)>,
) -> gpui::Stateful<gpui::Div> {
    let dark = p.is_dark;
    let raw = spec.is_raw_svg;
    let scale = spec.scale_factor;
    let (dl_src, dl_stem, dl_wb, dl_close, dl_png) = (
        spec.source.clone(),
        spec.stem.clone(),
        wb.clone(),
        on_close.clone(),
        spec.cached_png.clone(),
    );
    let (png_src, png_stem, png_wb, png_close, png_img) = (
        spec.source.clone(),
        spec.stem.clone(),
        wb.clone(),
        on_close.clone(),
        spec.cached_png,
    );
    let (svg_src, svg_stem, svg_wb, svg_close) = (spec.source, spec.stem, wb, on_close);
    popover_menu_row(
        SharedString::from(format!("{}-download", spec.id_prefix)),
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
        format_pill(format!("{}-dl-png", spec.id_prefix), "PNG", p).on_click(move |_, _, cx| {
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
        format_pill(format!("{}-dl-svg", spec.id_prefix), "SVG", p).on_click(move |_, _, cx| {
            cx.stop_propagation();
            svg_close(cx);
            export_diagram_svg(svg_src.clone(), raw, dark, &svg_stem, svg_wb.clone(), cx);
        }),
    )
}

/// Renders the shared `popover.rs` dropdown anchored to the `…` button.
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
    let menu_id = SharedString::from(format!("diag-more-menu-{id}"));
    let raw = opts.is_raw_svg;
    let st = cs.read(cx);
    let container_origin = st
        .bounds
        .get()
        .map(|b| (f32::from(b.origin.x), f32::from(b.origin.y)))
        .unwrap_or((0.0, 0.0));
    let anchor = anchor_from_button_bounds(&st.more_btn_bounds, window.mouse_position());
    let est_h = if opts.show_open_in_artifacts {
        146.0
    } else {
        114.0
    };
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

    let (copy_src, copy_wb, cs_copy) = (opts.source.clone(), wb.clone(), cs.clone());
    let copy_toast_msg = if raw {
        "Copied SVG code"
    } else {
        "Copied Mermaid code"
    };
    let copy_row = popover_menu_row(
        SharedString::from(format!("{id}-m-copy")),
        Some(IconName::Copy),
        "Copy as code",
        false,
        &p,
    )
    .on_click(move |_, _, cx| {
        close_menu(&cs_copy, cx);
        copy_toast(copy_src.clone(), copy_toast_msg, copy_wb.clone(), cx);
    });

    let png_image = match rendered {
        DiagramEntryState::Ready(Ok(e)) => Some(e.render_image.clone()),
        _ => None,
    };
    let cs_dl = cs.clone();
    let download_row = render_diagram_download_row(
        DiagramDownloadRowSpec {
            id_prefix: format!("{id}-m"),
            source: opts.source.clone(),
            is_raw_svg: raw,
            stem: opts.suggested_stem.clone(),
            cached_png: png_image,
            scale_factor: window.scale_factor(),
        },
        wb.clone(),
        p,
        std::rc::Rc::new(move |cx| close_menu(&cs_dl, cx)),
    );

    let next_mode = match mode {
        DiagramMode::Diagram => DiagramMode::Source,
        DiagramMode::Source => DiagramMode::Diagram,
    };
    let toggle_label = match mode {
        DiagramMode::Diagram => "Show code",
        DiagramMode::Source => "Show diagram",
    };
    let cs_mode = cs.clone();
    let mode_row = popover_menu_row(
        SharedString::from(format!("{id}-m-code")),
        Some(IconName::File),
        toggle_label,
        false,
        &p,
    )
    .on_click(move |_, _, cx| {
        cs_mode.update(cx, |s, cx| {
            s.menu_open = false;
            s.mode = next_mode;
            cx.notify();
        });
    });

    let art_row = opts.show_open_in_artifacts.then(|| {
        let (wb_a, src_a, cs_a) = (wb.clone(), opts.source.clone(), cs.clone());
        popover_menu_row(
            SharedString::from(format!("{id}-m-artifacts")),
            Some(IconName::PanelRight),
            "Open in Artifacts",
            false,
            &p,
        )
        .on_click(move |_, _, cx| {
            close_menu(&cs_a, cx);
            let target = PendingArtifactFocus::DiagramSource(src_a.clone());
            wb_a.update(cx, |s, cx| s.open_artifact_in_right_pane(Some(target), cx));
        })
    });

    let card = popover_surface(&p)
        .w(px(MENU_WIDTH_PX))
        .p(px(4.0))
        .child(copy_row)
        .child(download_row)
        .child(div().h(px(1.0)).mx(px(6.0)).my(px(4.0)).bg(p.hairline))
        .child(mode_row)
        .when_some(art_row, |c, r| c.child(r))
        .into_any_element();

    let cs_dismiss = cs.clone();
    let anchor_div = div().absolute().left(px(pos.left)).top(px(pos.top));
    render_anchored_popover(
        menu_id,
        anchor_div,
        card,
        move |cx| {
            cs_dismiss.update(cx, |s, cx| {
                if std::mem::take(&mut s.menu_open) {
                    cx.notify();
                    true
                } else {
                    false
                }
            })
        },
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
