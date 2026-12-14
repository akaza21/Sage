//! GPU grid viewport, block/outline cursor, and resize observer for `TerminalDock`.

use gpui::{
    Context, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, StyledText, Window, canvas, div, font,
    prelude::FluentBuilder as _, px,
};
use gpui_component::v_flex;
use sage_terminal::{MAX_COLUMNS, MAX_ROWS};

use crate::theme::{MONO_FONT_FAMILY, SagePalette};

use super::TerminalDock;
use super::ansi::{VisibleCursor, extract_viewport};
use super::header::{render_header, render_other_projects_popover};
use super::session::TerminalTab;

pub(super) const TERMINAL_LINE_HEIGHT: f32 = 17.0;

const TERMINAL_FONT_SIZE: f32 = 12.0;
const VIEWPORT_PAD_X: f32 = 10.0;
const VIEWPORT_PAD_Y: f32 = 6.0;
const FALLBACK_CELL_WIDTH: f32 = 7.2;

pub(super) fn render_dock(
    dock: &TerminalDock,
    window: &mut Window,
    cx: &mut Context<TerminalDock>,
) -> impl IntoElement {
    let palette = dock.state.read(cx).palette();
    let focused = dock.focus_handle.is_focused(window);
    let cell_width = measure_cell_width(window);

    let other_popover = render_other_projects_popover(dock, palette, cx);

    v_flex()
        .relative()
        .size_full()
        .rounded(px(10.0))
        .bg(palette.card)
        .border_1()
        .border_color(palette.hairline)
        .overflow_hidden()
        .child(render_header(dock, palette, focused, cx))
        .child(render_viewport(dock, palette, focused, cell_width, cx))
        .when_some(other_popover, |dock_el, pop| dock_el.child(pop))
}

fn measure_cell_width(window: &Window) -> f32 {
    let font_id = window.text_system().resolve_font(&font(MONO_FONT_FAMILY));
    window
        .text_system()
        .advance(font_id, px(TERMINAL_FONT_SIZE), 'M')
        .map(|size| f32::from(size.width))
        .ok()
        .filter(|w| (4.0..=24.0).contains(w))
        .unwrap_or(FALLBACK_CELL_WIDTH)
}

fn compute_grid_dims(width: f32, height: f32, cell_width: f32) -> (u16, u16) {
    let inner_w = (width - VIEWPORT_PAD_X * 2.0).max(cell_width * 20.0);
    let inner_h = (height - VIEWPORT_PAD_Y * 2.0).max(TERMINAL_LINE_HEIGHT * 4.0);
    let cols = ((inner_w / cell_width).floor() as u16).clamp(20, MAX_COLUMNS);
    let rows = ((inner_h / TERMINAL_LINE_HEIGHT).floor() as u16).clamp(4, MAX_ROWS);
    (cols, rows)
}

fn render_viewport(
    dock: &TerminalDock,
    palette: SagePalette,
    focused: bool,
    cell_width: f32,
    cx: &mut Context<TerminalDock>,
) -> impl IntoElement {
    let body = if let Some(tab) = dock.active_tab() {
        render_grid(tab, palette, focused, cell_width, cx).into_any_element()
    } else if dock.active_is_pending() {
        div()
            .p_3()
            .text_xs()
            .text_color(palette.text_muted)
            .child("Starting shell...")
            .into_any_element()
    } else {
        let note = dock
            .status_note
            .clone()
            .unwrap_or_else(|| "Click + to start a terminal session.".to_owned());
        div()
            .p_3()
            .text_xs()
            .text_color(palette.text_muted)
            .child(note)
            .into_any_element()
    };

    div()
        .id("terminal-direct-vt-viewport")
        .flex_1()
        .min_h_0()
        .w_full()
        .relative()
        .overflow_hidden()
        .bg(palette.card)
        .cursor_text()
        .track_focus(&dock.focus_handle)
        .key_context("Terminal")
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, window, cx| {
                this.other_projects_menu_open = false;
                window.focus(&this.focus_handle, cx);
                cx.notify();
            }),
        )
        .on_key_down(cx.listener(TerminalDock::on_key_down))
        .on_scroll(cx.listener(TerminalDock::on_scroll))
        .child(render_resize_observer(dock, cell_width, cx))
        .child(body)
}

fn render_resize_observer(
    dock: &TerminalDock,
    cell_width: f32,
    cx: &mut Context<TerminalDock>,
) -> impl IntoElement {
    let weak = cx.weak_entity();
    let (current_cols, current_rows) = (dock.viewport_cols, dock.viewport_rows);

    canvas(
        move |bounds, _window, cx| {
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            if width < 32.0 || height < 24.0 {
                return;
            }
            let (cols, rows) = compute_grid_dims(width, height, cell_width);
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

fn render_grid(
    tab: &TerminalTab,
    palette: SagePalette,
    focused: bool,
    cell_width: f32,
    cx: &mut Context<TerminalDock>,
) -> impl IntoElement {
    let snapshot = extract_viewport(&tab.term, palette, focused);
    let outline_cursor = if focused { None } else { snapshot.cursor };
    let offset = snapshot.display_offset;

    div()
        .relative()
        .size_full()
        .px(px(VIEWPORT_PAD_X))
        .py(px(VIEWPORT_PAD_Y))
        .font_family(MONO_FONT_FAMILY)
        .text_size(px(TERMINAL_FONT_SIZE))
        .line_height(px(TERMINAL_LINE_HEIGHT))
        .text_color(palette.text_primary)
        .child(
            div()
                .relative()
                .w_full()
                .children(snapshot.rows.into_iter().map(|(text, highlights)| {
                    div()
                        .h(px(TERMINAL_LINE_HEIGHT))
                        .w_full()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .when(!text.is_empty(), |row| {
                            row.child(StyledText::new(text).with_highlights(highlights))
                        })
                }))
                .when_some(outline_cursor, |box_el, cursor| {
                    box_el.child(render_outline_cursor(cursor, cell_width, palette))
                }),
        )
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

fn render_outline_cursor(
    cursor: VisibleCursor,
    cell_width: f32,
    palette: SagePalette,
) -> impl IntoElement {
    let width = if cursor.wide {
        cell_width * 2.0
    } else {
        cell_width
    };
    div()
        .absolute()
        .top(px(cursor.row as f32 * TERMINAL_LINE_HEIGHT))
        .left(px(cursor.col as f32 * cell_width))
        .w(px(width))
        .h(px(TERMINAL_LINE_HEIGHT))
        .border_1()
        .border_color(palette.accent)
        .rounded(px(1.0))
}
