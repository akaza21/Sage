//! GPU terminal viewport, cell-grid canvas, resize observer, find bar, paste guard, and
//! context menu for `TerminalDock` (`T2`–`T8`).

use gpui::{
    Context, FontWeight, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, font, hsla,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_domain::chat::WorkbenchWindowMode;
use sage_terminal::{MAX_COLUMNS, MAX_ROWS};
use sage_workbench_store::EditorValue;

use crate::theme::{MONO_FONT_FAMILY, SagePalette};

use super::ansi::extract_grid_snapshot;
use super::find::render_find_bar;
use super::grid_paint::render_cell_grid_canvas;
use super::header::render_header;
use super::menu::{render_context_menu, render_other_projects_popover, render_paste_guard_bar};
use super::session::TerminalTab;
use super::{TerminalDock, ViewportGeometry};

pub(super) const VIEWPORT_PAD_X: f32 = 12.0;
pub(super) const VIEWPORT_PAD_Y: f32 = 10.0;

const DEFAULT_TERMINAL_FONT_SIZE: f32 = 12.5;
const FALLBACK_CELL_WIDTH: f32 = 7.5;

fn resolved_font_metrics(dock: &TerminalDock, cx: &Context<TerminalDock>) -> (f32, f32) {
    let font_size = dock
        .state
        .read(cx)
        .editor_settings
        .get("terminal.fontSize")
        .and_then(|v| match v {
            EditorValue::Int(n) => Some((*n as f32).clamp(11.0, 18.0)),
            _ => None,
        })
        .unwrap_or(DEFAULT_TERMINAL_FONT_SIZE);
    let line_height = (font_size * 1.44).round().max(16.0);
    (font_size, line_height)
}

struct ViewportMetrics {
    font_size: f32,
    line_height: f32,
    cell_width: f32,
}

pub(super) fn render_dock(
    dock: &TerminalDock,
    window: &mut Window,
    cx: &mut Context<TerminalDock>,
) -> impl IntoElement {
    let (palette, embedded) = {
        let s = dock.state.read(cx);
        (s.palette(), s.window_mode == WorkbenchWindowMode::Agent)
    };
    let focused = dock.focus_handle.is_focused(window);
    let (font_size, line_height) = resolved_font_metrics(dock, cx);
    let cell_width = measure_cell_width(window, font_size);
    dock.sync_listener_metrics(palette.is_dark, cell_width, line_height);
    let metrics = ViewportMetrics {
        font_size,
        line_height,
        cell_width,
    };

    let other_popover = render_other_projects_popover(dock, palette, cx);
    let paste_bar = dock
        .pending_paste
        .as_deref()
        .map(|text| render_paste_guard_bar(text, palette, cx));

    let mut root = v_flex()
        .relative()
        .size_full()
        .bg(palette.card)
        .overflow_hidden();

    if !embedded {
        root = root
            .border_t_1()
            .border_color(palette.hairline)
            .child(render_header(dock, palette, cx));
    }

    root.when_some(paste_bar, |el, bar| el.child(bar))
        .child(render_viewport(
            dock, palette, embedded, focused, metrics, cx,
        ))
        .when_some(other_popover, |dock_el, pop| dock_el.child(pop))
}

fn measure_cell_width(window: &Window, font_size: f32) -> f32 {
    let font_id = window.text_system().resolve_font(&font(MONO_FONT_FAMILY));
    window
        .text_system()
        .advance(font_id, px(font_size), 'M')
        .map(|size| f32::from(size.width))
        .ok()
        .filter(|w| (4.0..=24.0).contains(w))
        .unwrap_or(FALLBACK_CELL_WIDTH)
}

fn compute_grid_dims(width: f32, height: f32, cell_width: f32, line_height: f32) -> (u16, u16) {
    let inner_w = (width - VIEWPORT_PAD_X * 2.0).max(cell_width * 20.0);
    let inner_h = (height - VIEWPORT_PAD_Y * 2.0).max(line_height * 4.0);
    let cols = ((inner_w / cell_width).floor() as u16).clamp(20, MAX_COLUMNS);
    let rows = ((inner_h / line_height).floor() as u16).clamp(4, MAX_ROWS);
    (cols, rows)
}

fn render_viewport(
    dock: &TerminalDock,
    palette: SagePalette,
    embedded: bool,
    focused: bool,
    metrics: ViewportMetrics,
    cx: &mut Context<TerminalDock>,
) -> impl IntoElement {
    let ViewportMetrics {
        font_size,
        line_height,
        cell_width,
    } = metrics;
    let active_key = dock.active_project_key();
    let has_project = active_key != super::HOME_TERMINAL_PROJECT_ID;
    let body = if let Some(tab) = dock.active_tab() {
        render_grid(
            dock,
            tab,
            palette,
            focused,
            font_size,
            line_height,
            cell_width,
            cx,
        )
        .into_any_element()
    } else if embedded && !has_project {
        v_flex()
            .flex_1()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .px(px(16.0))
            .child(
                Icon::new(IconName::SquareTerminal)
                    .size(px(18.0))
                    .text_color(palette.text_dim),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(palette.text_muted)
                    .text_center()
                    .child("Choose a project to open a terminal"),
            )
            .into_any_element()
    } else if dock.registry.project_count(&active_key) == 0 && dock.status_note.is_none() {
        let sheen = if palette.is_dark {
            hsla(0.0, 0.0, 1.0, 0.14)
        } else {
            hsla(0.0, 0.0, 0.0, 0.12)
        };
        let accent_hover = palette.accent_hover;
        let text_inverse = palette.text_inverse;
        v_flex()
            .flex_1()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .px(px(16.0))
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(palette.text_muted)
                    .text_center()
                    .child("No terminal running for this project"),
            )
            .child(
                h_flex()
                    .id("term-start-for-project")
                    .h(px(30.0))
                    .px(px(12.0))
                    .gap(px(6.0))
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .bg(palette.accent)
                    .border_1()
                    .border_color(sheen)
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(text_inverse)
                    .hover(move |s| s.bg(accent_hover))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_or_spawn_tab(true, cx);
                    }))
                    .child(
                        Icon::new(IconName::SquareTerminal)
                            .size(px(13.0))
                            .text_color(text_inverse),
                    )
                    .child("Start terminal"),
            )
            .into_any_element()
    } else {
        let note = dock
            .status_note
            .clone()
            .unwrap_or_else(|| "Starting shell...".to_owned());
        div()
            .px(px(VIEWPORT_PAD_X))
            .py(px(VIEWPORT_PAD_Y))
            .font_family(MONO_FONT_FAMILY)
            .text_size(px(font_size))
            .text_color(palette.text_muted)
            .child(note)
            .into_any_element()
    };

    let ctx_menu = dock
        .context_menu_pos
        .map(|pos| render_context_menu(dock, pos, palette, cx));
    let find_bar = dock.find_open.then(|| render_find_bar(dock, palette, cx));

    v_flex()
        .id("terminal-viewport")
        .flex_1()
        .min_h_0()
        .w_full()
        .relative()
        .overflow_hidden()
        .bg(palette.card)
        .cursor_text()
        .track_focus(&dock.focus_handle)
        .key_context("Terminal")
        .on_mouse_down(MouseButton::Left, cx.listener(TerminalDock::on_mouse_down))
        .on_mouse_down(MouseButton::Right, cx.listener(TerminalDock::on_mouse_down))
        .on_mouse_down(
            MouseButton::Middle,
            cx.listener(TerminalDock::on_mouse_down),
        )
        .on_mouse_move(cx.listener(TerminalDock::on_mouse_move))
        .on_mouse_up(MouseButton::Left, cx.listener(TerminalDock::on_mouse_up))
        .on_mouse_up(MouseButton::Right, cx.listener(TerminalDock::on_mouse_up))
        .on_mouse_up(MouseButton::Middle, cx.listener(TerminalDock::on_mouse_up))
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(TerminalDock::on_mouse_up_out),
        )
        .on_mouse_up_out(
            MouseButton::Right,
            cx.listener(TerminalDock::on_mouse_up_out),
        )
        .on_mouse_up_out(
            MouseButton::Middle,
            cx.listener(TerminalDock::on_mouse_up_out),
        )
        .on_key_down(cx.listener(TerminalDock::on_key_down))
        .on_scroll(cx.listener(TerminalDock::on_scroll))
        .child(render_resize_observer(dock, cell_width, line_height, cx))
        .child(body)
        .when_some(find_bar, |vp, bar| vp.child(bar))
        .when_some(ctx_menu, |vp, menu| vp.child(menu))
}

fn render_resize_observer(
    dock: &TerminalDock,
    cell_width: f32,
    line_height: f32,
    cx: &mut Context<TerminalDock>,
) -> impl IntoElement {
    let weak = cx.weak_entity();
    let geom = dock.viewport_geom.clone();
    let (current_cols, current_rows) = dock
        .active_tab()
        .map(|tab| (tab.cols, tab.rows))
        .unwrap_or((dock.viewport_cols, dock.viewport_rows));

    canvas(
        move |bounds, _window, cx| {
            geom.set(ViewportGeometry {
                origin: bounds.origin,
                size: bounds.size,
                cell_width,
                line_height,
            });
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            if width < 32.0 || height < 24.0 {
                return;
            }
            let (cols, rows) = compute_grid_dims(width, height, cell_width, line_height);
            if cols != current_cols || rows != current_rows {
                let weak = weak.clone();
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.apply_viewport_resize(rows, cols, cx);
                    });
                });
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

#[expect(
    clippy::too_many_arguments,
    reason = "grid render passes measured font metrics and focus state without allocating a wrapper"
)]
fn render_grid(
    dock: &TerminalDock,
    tab: &TerminalTab,
    palette: SagePalette,
    focused: bool,
    font_size: f32,
    line_height: f32,
    cell_width: f32,
    cx: &mut Context<TerminalDock>,
) -> impl IntoElement {
    let snapshot = extract_grid_snapshot(
        &tab.term,
        palette,
        focused,
        &dock.find_matches,
        dock.find_active_idx,
    );
    let offset = snapshot.display_offset;

    div()
        .relative()
        .size_full()
        .px(px(VIEWPORT_PAD_X))
        .py(px(VIEWPORT_PAD_Y))
        .child(render_cell_grid_canvas(
            snapshot,
            palette,
            focused,
            font_size,
            line_height,
            cell_width,
        ))
        .when(offset > 0, |this| {
            this.child(
                div()
                    .id("term-scroll-bottom-pill")
                    .absolute()
                    .bottom(px(6.0))
                    .right(px(10.0))
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded(px(999.0))
                    .bg(palette.popover)
                    .border_1()
                    .border_color(palette.hairline_strong)
                    .text_size(px(11.0))
                    .text_color(palette.accent_text)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.scroll_to_bottom(cx)))
                    .child(format!("+{offset} lines · Bottom")),
            )
        })
        .when(tab.ended, |this| {
            this.child(
                div()
                    .absolute()
                    .bottom(px(6.0))
                    .left(px(10.0))
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded(px(6.0))
                    .bg(palette.subcard)
                    .border_1()
                    .border_color(palette.hairline)
                    .text_size(px(11.0))
                    .text_color(palette.warning)
                    .child("[process exited]"),
            )
        })
}
