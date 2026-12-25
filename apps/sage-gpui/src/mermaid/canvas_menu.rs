//! Shared `popover.rs` diagram/media `…` dropdown (`Copy as code`, `Download image` [PNG / SVG],
//! optional `Show code` / `Show diagram`, optional `Open in Artifacts`) used by both inline
//! `DiagramCanvas` (diagram + code views) and the fullscreen Lightbox (`U5`).

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, Image, IntoElement, ParentElement as _, RenderImage, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, prelude::FluentBuilder as _, px,
};
use gpui_component::IconName;

use super::canvas_header::{DiagramCanvasOptions, DiagramCanvasState, DiagramMode, format_pill};
use super::card::DiagramEntryState;
use super::export::{
    export_diagram_png, export_diagram_png_from_source, export_diagram_svg, export_raw_bytes,
};
use crate::popover::{
    BoundsCell, anchor_from_button_bounds, closing, popover_surface, render_popover_at,
};
use crate::state::{PendingArtifactFocus, RightPaneLens, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{MenuRow, copy_and_toast, menu_separator};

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

type AppAction = Rc<dyn Fn(&mut App)>;
type Close = Rc<dyn Fn(&mut App) -> bool>;
type WindowAction = Rc<dyn Fn(&Window, &mut App)>;

/// Shared menu specification for both inline `DiagramCanvas` and fullscreen `Lightbox` `…` menus.
pub(crate) struct DiagramActionsMenuSpec {
    pub menu_id: SharedString,
    pub id_prefix: String,
    pub button_bounds: BoundsCell,
    pub copy_label: &'static str,
    pub copy_payload: String,
    pub copy_toast_msg: &'static str,
    pub download: DiagramDownloadKind,
    pub mode_toggle: Option<(&'static str, AppAction)>,
    pub artifacts_source: Option<(String, bool)>,
    pub wb: Entity<WorkbenchState>,
    pub palette: SagePalette,
    pub close: Close,
}

struct DiagramDownloadRowArgs<'a> {
    id_prefix: &'a str,
    source: String,
    raw: bool,
    stem: String,
    cached_png: Option<Arc<RenderImage>>,
    wb: Entity<WorkbenchState>,
    palette: SagePalette,
    close: Close,
}

/// Shared `"Download image"` menu row with both `PNG` and `SVG` pills (works identically in
/// Diagram view, Code view, and Lightbox, rasterizing on demand when no cached image is present).
fn render_diagram_download_row(args: DiagramDownloadRowArgs<'_>) -> gpui::Stateful<gpui::Div> {
    let DiagramDownloadRowArgs {
        id_prefix,
        source,
        raw,
        stem,
        cached_png,
        wb,
        palette: p,
        close,
    } = args;
    let dark = p.is_dark;
    let trigger_png: WindowAction = {
        let (src, stem, wb, close) = (source.clone(), stem.clone(), wb.clone(), close.clone());
        Rc::new(move |window: &Window, cx: &mut App| {
            close(cx);
            if let Some(ri) = cached_png.clone() {
                export_diagram_png(ri, &stem, wb.clone(), window, cx);
            } else {
                export_diagram_png_from_source(
                    src.clone(),
                    raw,
                    dark,
                    &stem,
                    wb.clone(),
                    window,
                    cx,
                );
            }
        })
    };
    let png_row = trigger_png.clone();
    MenuRow::new(format!("{id_prefix}-download"), "Download image")
        .icon(IconName::ArrowDown)
        .build(&p)
        .on_click(move |_, window, cx| png_row(window, cx))
        .child(
            format_pill(format!("{id_prefix}-dl-png"), "PNG", p).on_click(move |_, window, cx| {
                cx.stop_propagation();
                trigger_png(window, cx);
            }),
        )
        .child(
            format_pill(format!("{id_prefix}-dl-svg"), "SVG", p).on_click(move |_, window, cx| {
                cx.stop_propagation();
                close(cx);
                export_diagram_svg(source.clone(), raw, dark, &stem, wb.clone(), window, cx);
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
    let anchor = anchor_from_button_bounds(&spec.button_bounds, window.mouse_position());
    let has_lower = spec.mode_toggle.is_some() || spec.artifacts_source.is_some();

    let row = |name: &str, label: &'static str, icon: IconName, run: WindowAction| {
        let close = spec.close.clone();
        MenuRow::new(format!("{}-{name}", spec.id_prefix), label)
            .icon(icon)
            .build(&p)
            .on_click(move |_, window, cx| {
                close(cx);
                run(window, cx);
            })
    };
    let (payload, message, wb) = (spec.copy_payload, spec.copy_toast_msg, spec.wb.clone());
    let copy: WindowAction =
        Rc::new(move |_, cx| copy_and_toast(&wb, payload.clone(), message, cx));
    let copy_row = row("copy", spec.copy_label, IconName::Copy, copy);

    let download = |run| row("download", "Download image", IconName::ArrowDown, run);
    let wb = spec.wb.clone();
    let download_row = match spec.download {
        DiagramDownloadKind::Diagram {
            source,
            is_raw_svg,
            stem,
            cached_png,
        } => Some(render_diagram_download_row(DiagramDownloadRowArgs {
            id_prefix: &spec.id_prefix,
            source,
            raw: is_raw_svg,
            stem,
            cached_png,
            wb,
            palette: p,
            close: spec.close.clone(),
        })),
        DiagramDownloadKind::RenderImage { image, stem } => {
            Some(download(Rc::new(move |window, cx| {
                export_diagram_png(image.clone(), &stem, wb.clone(), window, cx);
            })))
        }
        DiagramDownloadKind::EncodedImage { image, stem } => {
            Some(download(Rc::new(move |window, cx| {
                let name = format!("{stem}.{}", image.format().extension());
                let bytes = image.bytes().to_vec();
                export_raw_bytes(bytes, &name, "image", wb.clone(), window, cx);
            })))
        }
        DiagramDownloadKind::None => None,
    };

    let mode_row = spec.mode_toggle.map(|(label, toggle)| {
        row(
            "code",
            label,
            IconName::File,
            Rc::new(move |_, cx| toggle(cx)),
        )
    });

    let art_row = spec.artifacts_source.map(|(source, close_lightbox)| {
        let wb = spec.wb.clone();
        let open: WindowAction = Rc::new(move |_, cx| {
            let target = PendingArtifactFocus::DiagramSource(source.clone());
            wb.update(cx, |s, cx| {
                if close_lightbox {
                    let _ = s.close_lightbox(cx);
                }
                s.open_artifact_in_right_pane(Some(target), cx);
                if close_lightbox {
                    s.open_right_pane_lens(RightPaneLens::Artifacts, cx);
                }
            });
        });
        row("artifacts", "Open in Artifacts", IconName::PanelRight, open)
    });

    let card = popover_surface(&p)
        .w(px(MENU_WIDTH_PX))
        .p(px(4.0))
        .child(copy_row)
        .children(download_row)
        .when(has_lower, |c| c.child(menu_separator(&p)))
        .children(mode_row)
        .children(art_row)
        .into_any_element();

    let close = spec.close;
    render_popover_at(
        spec.menu_id,
        anchor,
        (MENU_WIDTH_PX, 4.0),
        card,
        move |cx| close(cx),
        window,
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
    let button_bounds = cs.read(cx).more_btn_bounds.clone();
    let png_image = match rendered {
        DiagramEntryState::Ready(Ok(e)) if e.text_overlay.is_none() => Some(e.render_image.clone()),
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
    let cs_mode = cs.clone();
    render_diagram_actions_menu(
        DiagramActionsMenuSpec {
            menu_id: SharedString::from(format!("diag-more-menu-{id}")),
            id_prefix: format!("{id}-m"),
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
            close: Rc::new(closing(cs, |canvas| std::mem::take(&mut canvas.menu_open))),
        },
        window,
        cx,
    )
}
