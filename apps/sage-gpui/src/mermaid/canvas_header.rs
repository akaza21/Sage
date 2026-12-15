//! Minimal Codex-style hover controls (`…` menu trigger + Expand button) and state types
//! for `DiagramCanvas`.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    SharedString, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};

use super::card::{DiagramEntryState, DiagramRasterSpec, retry_cached_diagram};
use super::highlight::{HighlightedLine, highlight_code_lines, render_highlighted_code_list};
pub(super) use super::normalize::HOVER_GUTTER_H;
use crate::popover::{BoundsCell, PopoverDismissRegistry, bounds_tracker};
use crate::state::{LightboxImageItem, WorkbenchState};
use crate::theme::SagePalette;

const INLINE_CANVAS_H: f32 = 380.0;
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
    pub frameless: bool,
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
            frameless: true,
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
            frameless: false,
            show_open_in_artifacts: false,
            show_expand: true,
            canvas_height_px: ARTIFACT_CANVAS_H,
            suggested_stem: stem.to_owned(),
        }
    }
}

/// Window-scoped mode, hover popover state, viewport bounds, and highlighted source cache.
pub struct DiagramCanvasState {
    pub mode: DiagramMode,
    pub menu_open: bool,
    pub bounds: BoundsCell,
    pub more_btn_bounds: BoundsCell,
    pub was_visible: Rc<Cell<bool>>,
    pub settled_width_px: Rc<Cell<Option<f32>>>,
    pub pending_width_px: Rc<Cell<Option<f32>>>,
    pub width_debounce_gen: Rc<Cell<u64>>,
    pub(super) width_debounce_task: Option<gpui::Task<()>>,
    pub last_height_px: f32,
    pub(super) cached_source: Option<(u64, bool, Arc<Vec<HighlightedLine>>, usize)>,
}

impl Default for DiagramCanvasState {
    fn default() -> Self {
        Self {
            mode: DiagramMode::Diagram,
            menu_open: false,
            bounds: Rc::new(Cell::new(None)),
            more_btn_bounds: Rc::new(Cell::new(None)),
            was_visible: Rc::new(Cell::new(false)),
            settled_width_px: Rc::new(Cell::new(None)),
            pending_width_px: Rc::new(Cell::new(None)),
            width_debounce_gen: Rc::new(Cell::new(0)),
            width_debounce_task: None,
            last_height_px: 220.0,
            cached_source: None,
        }
    }
}

impl DiagramCanvasState {
    pub(super) fn schedule_width_debounce(
        &mut self,
        target_w: f32,
        next_gen: u64,
        cx: &mut gpui::Context<Self>,
    ) {
        let gen_ref = self.width_debounce_gen.clone();
        let sw_ref = self.settled_width_px.clone();
        let pw_ref = self.pending_width_px.clone();
        self.width_debounce_task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(100))
                .await;
            if gen_ref.get() != next_gen {
                return;
            }
            sw_ref.set(Some(target_w));
            pw_ref.set(None);
            let _ = weak.update(cx, |s, cx| {
                s.width_debounce_task = None;
                cx.notify();
            });
        }));
    }
}

pub(super) struct HoverControlsCtx<'a> {
    pub opts: &'a DiagramCanvasOptions,
    pub group: SharedString,
    pub menu_open: bool,
    pub rendered: &'a DiagramEntryState,
    pub cs: &'a Entity<DiagramCanvasState>,
    pub wb: &'a Entity<WorkbenchState>,
    pub palette: SagePalette,
}

/// Renders the two minimal top-right hover buttons (`…` and Expand) matching the Codex diagram UI.
pub(super) fn render_hover_controls(ctx: HoverControlsCtx<'_>, cx: &App) -> AnyElement {
    let (opts, p) = (ctx.opts, ctx.palette);
    let id = &opts.id;
    let menu_id = SharedString::from(format!("diag-more-menu-{id}"));
    let more_bounds = ctx.cs.read(cx).more_btn_bounds.clone();
    let (cs_more, menu_id_click) = (ctx.cs.clone(), menu_id);

    let more_btn = div()
        .relative()
        .rounded_full()
        .when(ctx.menu_open, |d| d.bg(p.row_selected))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(bounds_tracker(more_bounds))
        .child(
            Button::new(SharedString::from(format!("{id}-more")))
                .xsmall()
                .ghost()
                .compact()
                .icon(IconName::Ellipsis)
                .tooltip("Diagram options")
                .on_click(move |_, window, cx| {
                    let currently_open = cs_more.read(cx).menu_open;
                    let open = PopoverDismissRegistry::should_open_on_toggle(
                        menu_id_click.as_str(),
                        currently_open,
                        window,
                        cx,
                    );
                    cs_more.update(cx, |s, cx| {
                        s.menu_open = open;
                        cx.notify();
                    });
                }),
        );

    let expand_btn = opts.show_expand.then(|| {
        let preview = match ctx.rendered {
            DiagramEntryState::Ready(Ok(e)) => Some(e.render_image.clone()),
            _ => None,
        };
        let label = match ctx.rendered {
            DiagramEntryState::Ready(Ok(e)) => e.kind.to_owned(),
            _ if opts.is_raw_svg => "SVG".to_owned(),
            _ => "Diagram".to_owned(),
        };
        let item = LightboxImageItem {
            label,
            caption: "Ctrl+Scroll to zoom · Drag to pan · Double-click to fit".to_owned(),
            data_url: None,
            resource: None,
            decoded: None,
            render_image: preview,
            diagram_source: Some((opts.source.clone(), opts.is_raw_svg)),
        };
        let wb_e = ctx.wb.clone();
        let cs_e = ctx.cs.clone();
        div()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Button::new(SharedString::from(format!("{id}-exp")))
                    .xsmall()
                    .ghost()
                    .compact()
                    .icon(IconName::Maximize)
                    .tooltip("Expand diagram")
                    .on_click(move |_, _, cx| {
                        cs_e.update(cx, |s, _| s.menu_open = false);
                        let it = item.clone();
                        wb_e.update(cx, |s, cx| s.open_lightbox(vec![it], 0, cx));
                    }),
            )
    });

    // Reserved top gutter above the diagram so hover buttons never cover top-right nodes/actors.
    h_flex()
        .w_full()
        .h(px(HOVER_GUTTER_H))
        .px(px(4.0))
        .flex_shrink_0()
        .justify_end()
        .gap(px(4.0))
        .items_center()
        .when(!ctx.menu_open, |d| {
            d.invisible().group_hover(ctx.group, |s| s.visible())
        })
        .child(more_btn)
        .when_some(expand_btn, |r, b| r.child(b))
        .into_any_element()
}

/// Renders a cached syntax-highlighted Mermaid/SVG source viewer frame for `DiagramCanvas`.
pub(super) fn render_diagram_source_body(
    id: &str,
    source: &str,
    is_raw_svg: bool,
    max_h: f32,
    cs: &Entity<DiagramCanvasState>,
    p: SagePalette,
    cx: &mut App,
) -> AnyElement {
    use gpui_component::ActiveTheme as _;
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let mut h = DefaultHasher::new();
    source.hash(&mut h);
    let hash = h.finish();
    let (lines, max_chars) = {
        let existing = cs
            .read(cx)
            .cached_source
            .as_ref()
            .and_then(|(k, d, l, m)| (*k == hash && *d == p.is_dark).then(|| (l.clone(), *m)));
        if let Some(hit) = existing {
            hit
        } else {
            let lang = if is_raw_svg { "xml" } else { "mermaid" };
            let (hl_lines, mc, _) =
                highlight_code_lines(source, lang, cx.theme().highlight_theme.as_ref());
            let arc = Arc::new(hl_lines);
            cs.update(cx, |s, _| {
                s.cached_source = Some((hash, p.is_dark, arc.clone(), mc));
            });
            (arc, mc)
        }
    };
    div()
        .w_full()
        .rounded(px(8.0))
        .bg(p.subcard)
        .border_1()
        .border_color(p.hairline)
        .overflow_hidden()
        .child(render_highlighted_code_list(
            format!("{id}-src"),
            lines,
            max_chars,
            Some(max_h),
            p,
        ))
        .into_any_element()
}

pub fn plain_diagram_error(reason: &str) -> String {
    let clean = reason
        .trim()
        .strip_prefix("Mermaid parse error:")
        .unwrap_or(reason.trim())
        .trim();
    if clean.is_empty() {
        return "Could not render diagram.".to_owned();
    }
    let truncated: String = clean.chars().take(160).collect();
    if clean.chars().count() > 160 {
        format!("Could not render diagram: {truncated}…")
    } else {
        format!("Could not render diagram: {truncated}")
    }
}

pub(super) fn render_diagram_fallback(
    opts: &DiagramCanvasOptions,
    spec: DiagramRasterSpec,
    parse_error: Option<&str>,
    cs: &Entity<DiagramCanvasState>,
    wb: &Entity<WorkbenchState>,
    p: SagePalette,
) -> AnyElement {
    let id = opts.id.as_str();
    let cs_code = cs.clone();
    let msg = match parse_error {
        Some(reason) => plain_diagram_error(reason),
        None => "Diagram could not be shown right now.".to_owned(),
    };
    let retry_btn = parse_error.is_none().then(|| {
        let (src, raw, dark, cs_retry, wb_retry) = (
            opts.source.clone(),
            opts.is_raw_svg,
            p.is_dark,
            cs.clone(),
            wb.clone(),
        );
        Button::new(SharedString::from(format!("{id}-show-diagram")))
            .small()
            .secondary()
            .label("Show diagram")
            .on_click(move |_, _, cx| {
                retry_cached_diagram(&src, dark, raw, spec.max_display_w, spec.scale_factor, cx);
                cs_retry.update(cx, |_, cx| cx.notify());
                wb_retry.update(cx, |_, cx| cx.notify());
            })
    });
    v_flex()
        .w_full()
        .py(px(24.0))
        .px(px(16.0))
        .gap(px(10.0))
        .items_center()
        .justify_center()
        .child(div().text_xs().text_color(p.text_muted).child(msg))
        .child(
            h_flex()
                .gap(px(8.0))
                .items_center()
                .when_some(retry_btn, |r, b| r.child(b))
                .child(
                    Button::new(SharedString::from(format!("{id}-show-code-fb")))
                        .small()
                        .ghost()
                        .label("Show code")
                        .on_click(move |_, _, cx| {
                            cs_code.update(cx, |s, cx| {
                                s.mode = DiagramMode::Source;
                                cx.notify();
                            });
                        }),
                ),
        )
        .into_any_element()
}

pub(super) fn format_pill(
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
