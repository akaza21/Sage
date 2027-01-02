use std::time::{Duration, Instant};

use gpui::{
    Context, ElementInputHandler, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, canvas, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Copy, Paste, SelectAll};
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use sage_domain::chat::WorkbenchWindowMode;

use crate::actions::FindInFile;
use crate::loading::loading_line;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};
use crate::ui::{tinted_icon, words};

use super::ansi::extract_grid_snapshot;
use super::cells::{CellMetrics, VIEWPORT_PAD_X, VIEWPORT_PAD_Y};
use super::find::render_find_bar;
use super::grid_paint::render_cell_grid_canvas;
use super::header::render_header;
use super::header_menu::render_shell_menu;
use super::menu::{render_context_menu, render_other_projects_popover, render_paste_guard_bar};
use super::output::render_output;
use super::session::TerminalTab;
use super::{
    BottomPanelTab, HOME_TERMINAL_PROJECT_ID, TerminalDock, TerminalStatus, ViewportGeometry,
};

pub(super) fn render_dock(
    dock: &mut TerminalDock,
    window: &mut Window,
    cx: &mut Context<TerminalDock>,
) -> impl IntoElement {
    dock.sync_active_local_echo(cx);
    let state = dock.state.read(cx);
    let palette = state.palette();
    let embedded = state.window_mode == WorkbenchWindowMode::Agent;
    let cell = CellMetrics::read(state, window);
    dock.viewport_geom.set(ViewportGeometry {
        cell,
        ..dock.viewport_geom.get()
    });
    dock.tell_programs(cx);

    let root = v_flex().relative().size_full().overflow_hidden();
    let root = root.when(!embedded, |root| {
        root.child(render_header(dock, palette, cx))
    });
    if !embedded {
        match dock.active_panel_tab {
            BottomPanelTab::Output => return root.child(render_output(dock, palette)),
            BottomPanelTab::Problems => {
                return root.child(
                    div()
                        .debug_selector(|| "panel-problems".to_owned())
                        .flex_1()
                        .min_h_0()
                        .child(dock.problems.clone()),
                );
            }
            BottomPanelTab::Terminal => {}
        }
    }
    let tab_list = (!embedded).then(|| dock.render_tab_list(palette, cx));
    root.children(render_paste_guard_bar(dock, palette, cx))
        .child(
            h_flex()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .child(render_viewport(dock, palette, embedded, cell, window, cx))
                .children(tab_list.flatten()),
        )
        .children(render_other_projects_popover(dock, palette, cx))
}

fn render_viewport(
    dock: &TerminalDock,
    palette: SagePalette,
    embedded: bool,
    cell: CellMetrics,
    window: &mut Window,
    cx: &mut Context<TerminalDock>,
) -> impl IntoElement {
    let project = dock.active_project_key();
    let nothing_here = |text: &'static str| {
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .px(px(16.0))
            .child(words(13.0, palette.text_muted, text).text_center())
    };
    let body = if let Some(tab) = dock.active_tab() {
        render_grid(dock, tab, palette, cell, window, cx).into_any_element()
    } else if embedded
        && project == HOME_TERMINAL_PROJECT_ID
        && dock
            .registry
            .project_count_for_host(dock.active_host_id(), &project)
            == 0
        && dock.status.is_none()
    {
        let icon = tinted_icon(IconName::SquareTerminal, 18.0, palette.text_dim);
        nothing_here("Choose a project to open a terminal")
            .flex_col_reverse()
            .gap(px(8.0))
            .child(icon)
            .into_any_element()
    } else if dock
        .registry
        .project_count_for_host(dock.active_host_id(), &project)
        == 0
        && dock.status.is_none()
    {
        let start = Button::new("term-start-for-project")
            .primary()
            .small()
            .icon(IconName::SquareTerminal)
            .label("Start terminal")
            .on_click(cx.listener(|dock, _, _, cx| dock.open_tab(cx)));
        nothing_here("No terminal running for this project")
            .debug_selector(|| "term-empty-state".to_owned())
            .gap(px(10.0))
            .child(start)
            .into_any_element()
    } else {
        render_status(dock.status.as_ref(), palette, cx).into_any_element()
    };
    let menu_at = dock.context_menu_pos;
    let viewport = v_flex()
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
        .on_mouse_move(cx.listener(TerminalDock::on_mouse_move))
        .on_key_down(cx.listener(TerminalDock::on_key_down))
        .on_scroll(cx.listener(TerminalDock::on_scroll));
    [MouseButton::Left, MouseButton::Right, MouseButton::Middle]
        .into_iter()
        .fold(viewport, |viewport, button| {
            viewport
                .on_mouse_down(button, cx.listener(TerminalDock::on_mouse_down))
                .on_mouse_up(button, cx.listener(TerminalDock::on_mouse_up))
                .on_mouse_up_out(button, cx.listener(TerminalDock::on_mouse_up))
        })
        .child(render_size_observer(dock, cx))
        .child(body)
        .children(dock.find_open.then(|| render_find_bar(dock, palette, cx)))
        .children(menu_at.map(|at| render_context_menu(dock, at, palette, window, cx)))
        .children(render_shell_menu(dock, palette, window, cx))
}

fn render_size_observer(dock: &TerminalDock, cx: &mut Context<TerminalDock>) -> impl IntoElement {
    let entity = cx.entity();
    let weak = entity.downgrade();
    let focus_handle = dock.focus_handle.clone();
    let geom = dock.viewport_geom.clone();
    let current = dock.active_tab().map(TerminalTab::size);
    let shown = current.unwrap_or(dock.viewport_size);
    let takes_text = dock.takes_text();
    canvas(
        move |bounds, _, cx| {
            let cell = geom.get().cell;
            geom.set(ViewportGeometry { bounds, cell });
            if bounds.size.width < px(32.0) || bounds.size.height < px(24.0) {
                return;
            }
            let size = cell.grid_in(bounds.size);
            if size != shown {
                cx.defer(move |cx| {
                    weak.update(cx, |dock, cx| dock.apply_viewport_resize(size, cx))
                        .ok();
                });
            }
        },
        move |bounds, _, window, cx| {
            if takes_text {
                let handler = ElementInputHandler::new(bounds, entity);
                window.handle_input(&focus_handle, handler, cx);
            }
        },
    )
    .absolute()
    .inset_0()
}

fn render_grid(
    dock: &TerminalDock,
    tab: &TerminalTab,
    palette: SagePalette,
    cell: CellMetrics,
    window: &Window,
    cx: &mut Context<TerminalDock>,
) -> impl IntoElement {
    let focused = dock.focus_handle.is_focused(window);
    let (matches, active) = (&dock.find_matches, dock.find_active_idx);
    let mut snapshot = extract_grid_snapshot(&tab.term, palette, focused, matches, active);
    tab.local_echo
        .apply_overlay(&mut snapshot, palette, focused);
    let marked = dock.ime_marked_text.clone().filter(|_| !tab.ended);
    let marked = marked.map(|marked| {
        let at = cell.cursor_place(&tab.term);
        words(cell.font_size, palette.text_primary, marked)
            .absolute()
            .left(at.x)
            .top(at.y)
            .h(px(cell.height))
            .px(px(2.0))
            .bg(palette.subcard)
            .border_b_2()
            .border_color(palette.accent)
            .font_family(MONO_FONT_FAMILY)
            .line_height(px(cell.height))
            .whitespace_nowrap()
    });
    let pill = |text: String, color| {
        words(11.0, color, text)
            .absolute()
            .bottom(px(6.0))
            .px(px(8.0))
            .py(px(2.0))
            .border_1()
    };
    let offset = tab.term.grid().display_offset();
    let to_bottom = (offset > 0).then(|| {
        pill(format!("+{offset} lines · Bottom"), palette.accent_text)
            .id("term-scroll-bottom-pill")
            .right(px(10.0))
            .rounded(px(999.0))
            .bg(palette.popover)
            .border_color(palette.hairline_strong)
            .cursor_pointer()
            .on_click(cx.listener(|dock, _, _, cx| dock.scroll_to_bottom(cx)))
    });
    let is_cut_off = !tab.ended && !dock.state.read(cx).is_host_connected(&tab.host_id);
    let notice = if tab.ended {
        Some(("[process exited]", "term-process-exited"))
    } else {
        is_cut_off.then_some(("[not connected, waiting]", "term-not-connected"))
    };
    let notice = notice.map(|(text, selector)| {
        pill(text.to_owned(), palette.warning)
            .debug_selector(|| selector.to_owned())
            .left(px(10.0))
            .rounded(px(6.0))
            .bg(palette.subcard)
            .border_color(palette.hairline)
    });
    div()
        .relative()
        .size_full()
        .px(px(VIEWPORT_PAD_X))
        .py(px(VIEWPORT_PAD_Y))
        .child(render_cell_grid_canvas(snapshot, palette, focused, cell))
        .children(marked)
        .children(to_bottom)
        .children(notice)
}

fn render_status(
    status: Option<&TerminalStatus>,
    palette: SagePalette,
    cx: &mut Context<TerminalDock>,
) -> impl IntoElement {
    let row = h_flex()
        .px(px(VIEWPORT_PAD_X))
        .py(px(VIEWPORT_PAD_Y))
        .gap(px(8.0));
    let Some(TerminalStatus::Error(error)) = status else {
        return row
            .debug_selector(|| "term-starting-state".to_owned())
            .child(loading_line(
                "term-starting-spinner",
                "Starting terminal…",
                &palette,
            ));
    };
    row.debug_selector(|| "term-error-state".to_owned())
        .child(tinted_icon(IconName::CircleAlert, 14.0, palette.danger))
        .child(
            words(12.5, palette.text_primary, error.clone())
                .min_w_0()
                .whitespace_normal(),
        )
        .child(
            Button::new("term-retry-start")
                .flex_shrink_0()
                .ghost()
                .xsmall()
                .label("Retry")
                .on_click(cx.listener(|dock, _, _, cx| dock.open_tab(cx))),
        )
}

impl TerminalDock {
    fn sync_active_local_echo(&mut self, cx: &mut Context<Self>) {
        let runtime = self.state.read(cx).runtime.clone();
        let (ime, now) = (self.ime_marked_text.is_some(), Instant::now());
        if let Some(tab) = self.active_tab_mut() {
            let ctx = tab
                .local_echo
                .context_from_runtime(&runtime, tab.host_id, tab.ended, ime);
            tab.local_echo.sync_before_render(&tab.term, ctx, now);
        }
    }

    pub(super) fn reconcile_local_echo_output(
        &mut self,
        tab_id: usize,
        bytes: &[u8],
        now: Instant,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.state.read(cx).runtime.clone();
        let ime = self.ime_marked_text.is_some();
        if let Some(tab) = self.sessions.get_mut(&tab_id) {
            let ctx = tab
                .local_echo
                .context_from_runtime(&runtime, tab.host_id, tab.ended, ime);
            tab.local_echo.reconcile_output(&tab.term, bytes, ctx, now);
        }
    }

    pub(super) fn record_local_echo_input(&mut self, bytes: &[u8], cx: &mut Context<Self>) -> bool {
        let Some(tab_id) = self.active_tab_id() else {
            return false;
        };
        let runtime = self.state.read(cx).runtime.clone();
        let (ime, now) = (self.ime_marked_text.is_some(), Instant::now());
        let (changed, delay) = {
            let Some(tab) = self.sessions.get_mut(&tab_id) else {
                return false;
            };
            let ctx = tab
                .local_echo
                .context_from_runtime(&runtime, tab.host_id, tab.ended, ime);
            let changed = tab.local_echo.record_input(&tab.term, bytes, ctx, now);
            let delay = tab.local_echo.arm_stale_timer(ctx.rtt_ms, now, false);
            (changed, delay)
        };
        if let Some(delay) = delay {
            self.schedule_local_echo_timeout(tab_id, delay, cx);
        }
        changed
    }

    fn schedule_local_echo_timeout(&self, tab_id: usize, delay: Duration, cx: &mut Context<Self>) {
        cx.spawn(async move |dock, cx| {
            cx.background_executor().timer(delay).await;
            dock.update(cx, |dock, cx| {
                let runtime = dock.state.read(cx).runtime.clone();
                let (ime, now) = (dock.ime_marked_text.is_some(), Instant::now());
                let (changed, next_delay) = {
                    let Some(tab) = dock.sessions.get_mut(&tab_id) else {
                        return;
                    };
                    let ctx =
                        tab.local_echo
                            .context_from_runtime(&runtime, tab.host_id, tab.ended, ime);
                    let changed = tab.local_echo.sync_before_render(&tab.term, ctx, now);
                    let next_delay = tab.local_echo.arm_stale_timer(ctx.rtt_ms, now, true);
                    (changed, next_delay)
                };
                if let Some(next_delay) = next_delay {
                    dock.schedule_local_echo_timeout(tab_id, next_delay, cx);
                }
                if changed {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}
