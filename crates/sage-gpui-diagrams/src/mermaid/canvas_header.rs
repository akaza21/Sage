use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Div, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, RenderImage, Role, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::tooltip::Tooltip;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};

use super::card::{DiagramEntryState, make_diagram_cache_key, retry_cached_diagram};
use super::highlight::{highlighted_code, render_highlighted_code_list};
use super::node_annotations::{DiagramNodeHooks, render_annotate_toggle_button};
use super::raster::DiagramRasterSpec;
use sage_gpui_core::agent_shared::selection_scope::SelectionScope;
use sage_gpui_core::popover::{BoundsCell, PopoverDismissRegistry, bounds_tracker};
use sage_gpui_core::state::{LightboxImageItem, WorkbenchState};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{ghost_icon_button, words};

pub(super) const HOVER_GUTTER_H: f32 = 26.0;
const LONGEST_REASON: usize = 160;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum DiagramMode {
    #[default]
    Diagram,
    Source,
}

#[derive(Debug, Clone)]
pub struct DiagramCanvasOptions {
    pub(super) id: String,
    pub(super) source: String,
    pub(super) is_raw_svg: bool,
    pub(super) frameless: bool,
    pub(super) fill_pane_height: bool,
    pub(super) stem: String,
    pub(super) scrolls_in: Option<(SelectionScope, ScrollHandle)>,
    pub(super) node_hooks: Option<DiagramNodeHooks>,
}

impl DiagramCanvasOptions {
    pub fn inline_chat(id: impl Into<String>, source: &str, is_raw_svg: bool) -> Self {
        Self {
            frameless: true,
            ..Self::artifact_pane(id, source, is_raw_svg, "")
        }
    }

    pub fn artifact_pane(
        id: impl Into<String>,
        source: &str,
        is_raw_svg: bool,
        title: &str,
    ) -> Self {
        let stem = match title.trim() {
            "" if is_raw_svg => "svg-diagram",
            "" => "mermaid-diagram",
            _ => title,
        };
        Self {
            id: id.into(),
            source: source.to_owned(),
            is_raw_svg,
            frameless: false,
            fill_pane_height: false,
            stem: stem.to_owned(),
            scrolls_in: None,
            node_hooks: None,
        }
    }

    pub fn with_fill_pane_height(mut self) -> Self {
        self.fill_pane_height = true;
        self
    }

    pub fn with_node_annotations(mut self, hooks: DiagramNodeHooks) -> Self {
        self.node_hooks = Some(hooks);
        self
    }

    pub fn with_scrolls_in(mut self, scope: SelectionScope, scroll_handle: ScrollHandle) -> Self {
        self.scrolls_in = Some((scope, scroll_handle));
        self
    }

    pub(super) fn max_height(&self) -> f32 {
        if self.frameless { 380.0 } else { 480.0 }
    }
}

pub(super) struct DiagramCanvasState {
    pub mode: DiagramMode,
    pub menu_open: bool,
    pub annotate_mode: bool,
    pub bounds: BoundsCell,
    pub more_btn_bounds: BoundsCell,
    pub was_visible: Rc<Cell<bool>>,
    pub last_height_px: f32,
    pub picture_in_view: Option<Arc<RenderImage>>,
}

pub(super) struct DiagramCard<'a> {
    pub opts: &'a DiagramCanvasOptions,
    pub entry: DiagramEntryState,
    pub spec: DiagramRasterSpec,
    pub canvas: &'a Entity<DiagramCanvasState>,
    pub state: &'a Entity<WorkbenchState>,
    pub palette: SagePalette,
}

pub fn menu_button(
    id: String,
    label: &'static str,
    bounds: BoundsCell,
    toggle: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    div()
        .relative()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(bounds_tracker(bounds))
        .child(
            ghost_icon_button(id, IconName::Ellipsis, label)
                .on_click(move |_, window, cx| toggle(window, cx)),
        )
}

impl DiagramCard<'_> {
    pub(super) fn menu_id(&self) -> SharedString {
        format!("diag-more-menu-{}", self.opts.id).into()
    }

    pub(super) fn shows(&self, mode: DiagramMode) -> Rc<dyn Fn(&mut App)> {
        let canvas = self.canvas.clone();
        Rc::new(move |cx| {
            canvas.update(cx, |canvas, cx| {
                canvas.mode = mode;
                cx.notify();
            });
        })
    }

    pub(super) fn render_controls(&self, group: SharedString, cx: &App) -> AnyElement {
        let (opts, id, p) = (self.opts, &self.opts.id, self.palette);
        let canvas = self.canvas.read(cx);
        let (menu_open, annotate_mode) = (canvas.menu_open, canvas.annotate_mode);
        let annotate_btn = opts.node_hooks.is_some().then(|| {
            let ent = self.canvas.clone();
            render_annotate_toggle_button(id, annotate_mode, p, move |_, cx| {
                ent.update(cx, |st, cx| {
                    st.annotate_mode = !st.annotate_mode;
                    cx.notify();
                });
            })
        });
        let (menu_id, toggled) = (self.menu_id(), self.canvas.clone());
        let more = menu_button(
            format!("{id}-more"),
            "Diagram options",
            canvas.more_btn_bounds.clone(),
            move |window, cx| {
                let is_open = toggled.read(cx).menu_open;
                let open =
                    PopoverDismissRegistry::should_open_on_toggle(&menu_id, is_open, window, cx);
                toggled.update(cx, |canvas, cx| {
                    canvas.menu_open = open;
                    cx.notify();
                });
            },
        );

        let drawn = self.entry.drawn();
        let kind = if opts.is_raw_svg { "SVG" } else { "Diagram" };
        let enlarged = LightboxImageItem {
            label: drawn.map_or(kind, |drawn| drawn.kind).to_owned(),
            caption: String::new(),
            data_url: None,
            resource: None,
            decoded: None,
            render_image: drawn.map(|drawn| drawn.render_image.clone()),
            diagram_source: Some((opts.source.clone(), opts.is_raw_svg)),
            diagram_extras: super::pack_lightbox_diagram_extras(
                drawn.and_then(|drawn| drawn.text_overlay.clone()),
                drawn.and_then(|drawn| drawn.hit_index.clone()),
            ),
        };
        let (canvas, state) = (self.canvas.clone(), self.state.clone());
        let expand = ghost_icon_button(format!("{id}-exp"), IconName::Maximize, "Expand diagram")
            .on_click(move |_, _, cx| {
                canvas.update(cx, |canvas, _| canvas.menu_open = false);
                state.update(cx, |state, cx| {
                    state.open_lightbox(vec![enlarged.clone()], 0, cx);
                });
            });

        let bar = if opts.frameless {
            h_flex()
                .w_full()
                .h(px(HOVER_GUTTER_H))
                .px(px(4.0))
                .flex_shrink_0()
                .justify_end()
                .gap(px(4.0))
        } else {
            h_flex()
                .absolute()
                .top(px(6.0))
                .right(px(6.0))
                .p(px(2.0))
                .gap(px(2.0))
                .rounded(px(7.0))
                .bg(p.popover)
                .border_1()
                .border_color(p.hairline_strong)
                .shadow_sm()
        };
        bar.when(!menu_open && !annotate_mode, |bar| {
            bar.invisible().group_hover(group, |bar| bar.visible())
        })
        .children(annotate_btn)
        .child(
            more.rounded_full()
                .when(menu_open, |more| more.bg(p.row_selected)),
        )
        .child(
            div()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(expand),
        )
        .into_any_element()
    }

    pub(super) fn render_source(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        let (opts, p) = (self.opts, self.palette);
        let id = format!("{}-src", opts.id);
        let language = if opts.is_raw_svg { "xml" } else { "mermaid" };
        let code = highlighted_code(&id, &opts.source, language, window, cx);
        div()
            .w_full()
            .rounded(px(8.0))
            .bg(p.subcard)
            .border_1()
            .border_color(p.hairline)
            .overflow_hidden()
            .child(render_highlighted_code_list(
                id,
                &code,
                Some(opts.max_height()),
                p,
            ))
            .into_any_element()
    }

    pub(super) fn render_fallback(&self, parse_error: Option<&str>) -> AnyElement {
        let (opts, p) = (self.opts, self.palette);
        let message = parse_error.map_or_else(
            || "Diagram could not be shown right now.".to_owned(),
            plain_diagram_error,
        );
        let button = |name: &str, label: &'static str| {
            Button::new(SharedString::from(format!("{}-{name}", opts.id)))
                .small()
                .label(label)
        };
        let retry = parse_error.is_none().then(|| {
            let scale = self.spec.scale_factor;
            let key = make_diagram_cache_key(&opts.source, p.is_dark, opts.is_raw_svg, scale);
            let (canvas, state) = (self.canvas.clone(), self.state.clone());
            button("show-diagram", "Show diagram")
                .secondary()
                .on_click(move |_, _, cx| {
                    retry_cached_diagram(key, cx);
                    canvas.update(cx, |_, cx| cx.notify());
                    state.update(cx, |_, cx| cx.notify());
                })
        });
        let show_code = self.shows(DiagramMode::Source);
        v_flex()
            .w_full()
            .py(px(24.0))
            .px(px(16.0))
            .gap(px(10.0))
            .items_center()
            .justify_center()
            .child(
                div()
                    .text_size(ui_px(12.0))
                    .text_color(p.text_muted)
                    .child(message),
            )
            .child(
                h_flex().gap(px(8.0)).children(retry).child(
                    button("show-code-fb", "Show code")
                        .ghost()
                        .on_click(move |_, _, cx| show_code(cx)),
                ),
            )
            .into_any_element()
    }
}

fn plain_diagram_error(reason: &str) -> String {
    let reason = reason.trim();
    let reason = reason
        .strip_prefix("Mermaid parse error:")
        .unwrap_or(reason)
        .trim();
    match reason.char_indices().nth(LONGEST_REASON) {
        _ if reason.is_empty() => "Could not render diagram.".to_owned(),
        Some((end, _)) => format!("Could not render diagram: {}…", &reason[..end]),
        None => format!("Could not render diagram: {reason}"),
    }
}

pub(super) fn format_pill(
    id: impl Into<SharedString>,
    label: &'static str,
    p: SagePalette,
) -> Stateful<Div> {
    let name = SharedString::from(format!("Save as {label}"));
    words(10.0, p.text_secondary, label)
        .id(id.into())
        .role(Role::Button)
        .aria_label(name.clone())
        .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx))
        .px(px(5.0))
        .py(px(1.0))
        .rounded(px(4.0))
        .bg(p.row_selected)
        .cursor_pointer()
        .hover(move |h| h.bg(p.row_pressed).text_color(p.text_primary))
}
