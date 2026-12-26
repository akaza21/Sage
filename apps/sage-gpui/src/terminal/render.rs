//! GPU terminal viewport, cell-grid canvas, resize observer, find bar, paste guard, and
//! context menu for `TerminalDock` (`T2`–`T8`).

use gpui::{
    Context, ElementInputHandler, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, canvas, div, font,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Copy, Paste, SelectAll};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::chat::WorkbenchWindowMode;
use sage_terminal::{MAX_COLUMNS, MAX_ROWS};
use sage_workbench_store::EditorValue;

use crate::editor::FindInFile;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

use super::ansi::extract_grid_snapshot;
use super::find::render_find_bar;
use super::grid_paint::render_cell_grid_canvas;
use super::header::{render_header, render_terminal_status_body};
use super::header_menu::render_shell_menu;
use super::menu::{render_context_menu, render_other_projects_popover, render_paste_guard_bar};
use super::output::render_output;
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

    let mut root = v_flex().relative().size_full().overflow_hidden();

    if !embedded {
        root = root.child(render_header(dock, palette, cx));
    }

    if !embedded && dock.output_on_top() {
        return root.child(render_output(dock, palette));
    }

    let tab_list = if embedded {
        None
    } else {
        dock.render_tab_list(palette, cx)
    };
    root.when_some(paste_bar, |el, bar| el.child(bar))
        .child(
            h_flex()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .child(render_viewport(
                    dock, palette, embedded, focused, metrics, window, cx,
                ))
                .children(tab_list),
        )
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
    window: &Window,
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
    } else if dock
        .registry
        .project_count_for_host(dock.active_host_id(), &active_key)
        == 0
        && dock.status.is_none()
    {
        v_flex()
            .debug_selector(|| "term-empty-state".to_owned())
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
                Button::new("term-start-for-project")
                    .primary()
                    .small()
                    .icon(IconName::SquareTerminal)
                    .label("Start terminal")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_or_spawn_tab(true, cx);
                    })),
            )
            .into_any_element()
    } else {
        render_terminal_status_body(
            dock.status.as_ref(),
            VIEWPORT_PAD_X,
            VIEWPORT_PAD_Y,
            palette,
            cx,
        )
    };

    let ctx_menu = dock
        .context_menu_pos
        .map(|pos| render_context_menu(dock, pos, palette, cx));
    let find_bar = dock.find_open.then(|| render_find_bar(dock, palette, cx));

    v_flex()
        .id("terminal-viewport")
        .flex_1()
        .min_w_0()
        .h_full()
        .relative()
        .overflow_hidden()
        .bg(palette.card)
        .cursor_text()
        .track_focus(&dock.focus_handle)
        .key_context("Terminal")
        .on_action(cx.listener(|dock, _: &Copy, _, cx| dock.copy_selection(cx)))
        .on_action(cx.listener(|dock, _: &Paste, _, cx| dock.paste_clipboard(cx)))
        .on_action(cx.listener(|dock, _: &SelectAll, _, cx| dock.select_all_active(cx)))
        .on_action(cx.listener(|dock, _: &FindInFile, _, cx| dock.open_find(cx)))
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
        .children(ctx_menu)
        .children(render_shell_menu(dock, palette, window, cx))
}

fn render_resize_observer(
    dock: &TerminalDock,
    cell_width: f32,
    line_height: f32,
    cx: &mut Context<TerminalDock>,
) -> impl IntoElement {
    let entity = cx.entity();
    let weak = entity.downgrade();
    let focus_handle = dock.focus_handle.clone();
    let has_active_tab = dock.active_tab().is_some();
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
        move |bounds, _, window, cx| {
            if has_active_tab {
                window.handle_input(
                    &focus_handle,
                    ElementInputHandler::new(bounds, entity.clone()),
                    cx,
                );
            }
        },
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
    let ime_overlay = dock
        .ime_marked_text
        .as_deref()
        .filter(|s| !s.is_empty() && !tab.ended)
        .map(|marked| {
            let cursor = tab.term.grid().cursor.point;
            let row = (cursor.line.0 + offset as i32).max(0) as f32;
            let col = cursor.column.0 as f32;
            div()
                .absolute()
                .left(px(VIEWPORT_PAD_X + col * cell_width))
                .top(px(VIEWPORT_PAD_Y + row * line_height))
                .h(px(line_height))
                .px(px(2.0))
                .bg(palette.subcard)
                .border_b_2()
                .border_color(palette.accent)
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(font_size))
                .line_height(px(line_height))
                .text_color(palette.text_primary)
                .whitespace_nowrap()
                .child(marked.to_owned())
        });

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
        .when_some(ime_overlay, |this, el| this.child(el))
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
                    .debug_selector(|| "term-process-exited".to_owned())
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
