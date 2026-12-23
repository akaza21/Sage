//! Editor Mode root view (`EditorView`).
//!
//! Eliminates `WorkbenchState::notify()` drag & cursor fan-out by holding local
//! `drag_rail_width` during splitter drags (committing once on drop) and subscribing
//! directly to `CodeTabEvent::CursorChanged` for status-bar cursor coordinates.

mod code_tab;
mod code_tab_bar;
mod code_tab_find;
mod code_tab_find_view;
mod code_tab_io;
mod code_tab_sync;
pub(crate) mod diff_inline;
pub mod diff_model;
pub(crate) mod diff_render;
pub mod diff_surface;
mod diff_tab;
pub mod dir_tree;
pub mod git_rules;
pub mod image_tab;
mod rail;
mod rail_activity;
mod rail_explorer;
mod rail_explorer_crud;
mod rail_explorer_view;
mod rail_git;
mod rail_git_chrome;
mod rail_git_folder_rows;
mod rail_git_groups;
mod rail_git_menus;
mod rail_git_ops;
mod rail_git_rows;
mod rail_git_sections;
pub mod rail_git_tree;
mod rail_outline;
mod rail_rows;
mod rail_search;
mod rail_search_filters;
pub mod rail_search_model;
mod rail_search_rows;
pub mod review_bar;
mod review_parts;
mod review_popover;
mod status_bar;
pub mod symbols;
mod tab_strip;
mod view_tabs;
#[cfg(test)]
mod w8_editor_tests;

use std::collections::{HashMap, HashSet};

use gpui::{
    App, Context, DragMoveEvent, Entity, FocusHandle, Focusable as _, Subscription, Window, div,
    prelude::*,
};
use gpui_component::{Rope, h_flex, v_flex};
use sage_domain::chat::EDITOR_TOOL_RAIL_BOUNDS;
use sage_git::diff::GitDiffScope;
use sage_ui_model::EditorChatPopoverMode;

use crate::settings::EditorSettingsTab;
use crate::shell::splitter::{
    SPLITTER_WIDTH_PX, SplitterDrag, SplitterKind, render_vertical_splitter_with_click,
};
use crate::state::WorkbenchState;
use crate::terminal::TerminalDock;

use self::code_tab::CodeTabView;
pub use self::code_tab::format_line_ending_label;
pub(crate) use self::code_tab::{
    FindInFile, FindNext, FindPrevious, GoToLine, GoToSymbol, ReplaceAllInFile, ReplaceInFile,
    SaveFile,
};
pub use self::code_tab_io::resolve_post_save_dirty;
use self::diff_tab::DiffTabView;
pub use self::dir_tree::select_visible_refresh_subtree;
use self::image_tab::ImageTabView;
use self::rail::{EditorRail, EditorRailEvent};
use self::rail_search_model::SearchJumpTarget;
use self::review_bar::render_review_bar;
use self::review_popover::ReviewPopover;
use self::status_bar::render_status_bar;
pub use self::status_bar::welcome_modified_files;
use self::tab_strip::{render_close_confirm_banner, render_tab_context_menu, render_tab_strip};

const DEFAULT_EDITOR_TERMINAL_HEIGHT: f32 = 240.0;
const MIN_EDITOR_TERMINAL_HEIGHT: f32 = 100.0;

#[derive(Clone, Copy)]
struct TerminalHeightDrag;

pub(crate) struct ActiveCode {
    pub(crate) text: Rope,
    pub(crate) path: String,
    pub(crate) cursor: (usize, usize),
}

pub struct EditorView {
    pub state: Entity<WorkbenchState>,
    rail: Entity<EditorRail>,
    terminal_dock: Entity<TerminalDock>,
    review_popover: Entity<ReviewPopover>,
    code_tabs: HashMap<String, (Entity<CodeTabView>, Subscription)>,
    image_tabs: HashMap<String, Entity<ImageTabView>>,
    diff_tabs: HashMap<String, Entity<DiffTabView>>,
    settings_tab: Option<Entity<EditorSettingsTab>>,
    pub(super) confirm_close_tab: Option<String>,
    pub(super) hovered_tab: Option<String>,
    pub(super) tab_context_menu: Option<crate::file_actions::FileContextMenuTarget>,
    pub(super) root_bounds: crate::popover::BoundsCell,
    pending_jump: Option<SearchJumpTarget>,
    pending_diff_scope: Option<(String, Option<GitDiffScope>)>,
    active_line_col: (usize, usize),
    drag_rail_width: Option<f32>,
    terminal_height: f32,
    _subs: Vec<Subscription>,
}

impl EditorView {
    pub fn new(
        state: Entity<WorkbenchState>,
        terminal_dock: Entity<TerminalDock>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let rail = cx.new(|cx| EditorRail::new(state.clone(), window, cx));
        let review_popover = cx.new(|cx| ReviewPopover::new(state.clone(), window, cx));
        let state_sub = cx.observe(&state, |this, _, cx| {
            this.prune_closed_tabs(cx);
            cx.notify();
        });
        let rail_sub = cx.subscribe(&rail, |this, _, ev: &EditorRailEvent, cx| match ev {
            EditorRailEvent::JumpToLine(line) => this.jump_to_line(*line, cx),
            EditorRailEvent::JumpToMatch(target) => this.jump_to_match(target.clone(), cx),
            EditorRailEvent::OpenScopedDiff(resource, scope) => {
                let res = resource.clone();
                let sc = *scope;
                let pid = this
                    .state
                    .read(cx)
                    .active_project
                    .as_ref()
                    .map(|p| p.id.clone());
                if let Some(pid) = pid {
                    let tab_id = format!("diff:{pid}:{}:{}", res.root_id, res.relative_path);
                    if let Some(existing) = this.diff_tabs.get(&tab_id).cloned() {
                        existing.update(cx, |d, cx| d.set_scope(sc, cx));
                    } else {
                        this.pending_diff_scope = Some((tab_id, sc));
                    }
                    this.state.update(cx, |st, cx| st.open_diff_tab(res, cx));
                }
            }
        });
        let bounds_sub = cx.observe_window_bounds(window, |_, _, cx| cx.notify());
        Self {
            state,
            rail,
            terminal_dock,
            review_popover,
            code_tabs: HashMap::new(),
            image_tabs: HashMap::new(),
            diff_tabs: HashMap::new(),
            settings_tab: None,
            confirm_close_tab: None,
            hovered_tab: None,
            tab_context_menu: None,
            root_bounds: std::rc::Rc::new(std::cell::Cell::new(None)),
            pending_jump: None,
            pending_diff_scope: None,
            active_line_col: (1, 1),
            drag_rail_width: None,
            terminal_height: DEFAULT_EDITOR_TERMINAL_HEIGHT,
            _subs: vec![state_sub, rail_sub, bounds_sub],
        }
    }

    pub(crate) fn active_code(&self, cx: &App) -> Option<ActiveCode> {
        let tab = self.state.read(cx).active_editor_tab_id.as_ref()?;
        let code = self.code_tabs.get(tab)?.0.read(cx);
        Some(ActiveCode {
            text: code.editor.read(cx).text().clone(),
            path: code.resource.relative_path.clone(),
            cursor: code.cursor_line_col(),
        })
    }

    pub(crate) fn code_focus(&self, cx: &App) -> Option<FocusHandle> {
        let tab = self.state.read(cx).active_editor_tab_id.as_ref()?;
        let code = self.code_tabs.get(tab)?.0.read(cx);
        Some(code.editor.focus_handle(cx))
    }

    pub(crate) fn jump_to_match(&mut self, target: SearchJumpTarget, cx: &mut Context<Self>) {
        self.pending_jump = Some(target);
        cx.notify();
    }

    pub(crate) fn close_active_tab(&mut self, cx: &mut Context<Self>) {
        if let Some(tab_id) = self.state.read(cx).active_editor_tab_id.clone() {
            self.request_close_tab(tab_id, cx);
        }
    }

    fn finish_rail_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(final_w) = self.drag_rail_width.take() {
            self.rail.update(cx, |r, cx| r.set_live_width(None, cx));
            self.state.update(cx, |s, cx| {
                s.set_editor_tool_rail_width(final_w, cx);
                s.persist_layout();
            });
            cx.notify();
        }
    }

    fn handle_rail_drag(&mut self, event: &DragMoveEvent<SplitterDrag>, cx: &mut Context<Self>) {
        if event.drag(cx).kind != SplitterKind::EditorToolRail {
            return;
        }
        let local_x = f32::from(event.event.position.x - event.bounds.origin.x);
        let raw_w = local_x - 48.0 - SPLITTER_WIDTH_PX * 0.5;
        let clamped = raw_w.round().clamp(
            f32::from(EDITOR_TOOL_RAIL_BOUNDS.0),
            f32::from(EDITOR_TOOL_RAIL_BOUNDS.2),
        );
        if self
            .drag_rail_width
            .is_none_or(|prev| (prev - clamped).abs() >= 0.5)
        {
            self.drag_rail_width = Some(clamped);
            self.rail
                .update(cx, |r, cx| r.set_live_width(Some(clamped), cx));
            cx.notify();
        }
    }

    fn prune_closed_tabs(&mut self, cx: &mut Context<Self>) {
        let open_ids: HashSet<String> = self
            .state
            .read(cx)
            .editor_tabs
            .iter()
            .map(|t| t.id.clone())
            .collect();
        self.code_tabs.retain(|id, _| open_ids.contains(id));
        let closed_image_ids: Vec<String> = self
            .image_tabs
            .keys()
            .filter(|id| !open_ids.contains(*id))
            .cloned()
            .collect();
        for id in closed_image_ids {
            if let Some(view) = self.image_tabs.remove(&id) {
                view.update(cx, |tab, cx| tab.clear_image(cx));
            }
        }
        self.diff_tabs.retain(|id, _| open_ids.contains(id));
        if !open_ids.contains("settings") {
            self.settings_tab = None;
        }
        if let Some(hovered) = &self.hovered_tab
            && !open_ids.contains(hovered)
        {
            self.hovered_tab = None;
        }
        if let Some(pending) = &self.confirm_close_tab
            && !open_ids.contains(pending)
        {
            self.confirm_close_tab = None;
        }
    }
}

impl Render for EditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.drag_rail_width.is_some() && !cx.has_active_drag() {
            self.finish_rail_drag(cx);
        }
        let (
            palette,
            tabs,
            active_id,
            editor_origin,
            popover_mode,
            show_status,
            sidebar_collapsed,
            terminal_open,
        ) = {
            let st = self.state.read(cx);
            let mode = st
                .editor_review
                .session
                .as_ref()
                .map(|s| s.popover_mode)
                .unwrap_or(EditorChatPopoverMode::Closed);
            (
                st.palette(),
                st.editor_tabs.clone(),
                st.active_editor_tab_id.clone(),
                st.editor_origin.clone(),
                mode,
                st.show_editor_status_bar,
                st.sidebar_collapsed,
                st.terminal_open,
            )
        };

        let active_tab = active_id
            .as_deref()
            .and_then(|id| tabs.iter().find(|t| t.id == id).cloned());
        let review_bar = render_review_bar(&self.state, palette, cx);
        let tab_strip = render_tab_strip(
            &tabs,
            active_id.as_deref(),
            self.hovered_tab.as_deref(),
            editor_origin.as_ref(),
            &self.state,
            palette,
            cx,
        );
        let confirm_banner = self.confirm_close_tab.clone().and_then(|pending_id| {
            tabs.iter()
                .find(|t| t.id == pending_id)
                .map(|t| render_close_confirm_banner(pending_id, t.title.clone(), palette, cx))
        });
        let (body, mut active_meta) = self.active_tab_element(active_tab, palette, window, cx);
        if active_meta.line_col.is_none() {
            active_meta.line_col = Some(self.active_line_col);
        }
        let status = show_status.then(|| render_status_bar(&self.state, active_meta, palette, cx));

        let is_docked = popover_mode == EditorChatPopoverMode::Docked;
        let is_overlay = matches!(
            popover_mode,
            EditorChatPopoverMode::Floating | EditorChatPopoverMode::Pill
        );

        let viewport_h = f32::from(window.viewport_size().height);
        let max_term_h = (viewport_h * 0.6).max(MIN_EDITOR_TERMINAL_HEIGHT);
        let term_h = self
            .terminal_height
            .clamp(MIN_EDITOR_TERMINAL_HEIGHT, max_term_h);

        let center_canvas = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(palette.card)
            .border_l_1()
            .border_color(palette.hairline)
            .overflow_hidden()
            .on_drag_move::<TerminalHeightDrag>(cx.listener(
                move |this, event: &DragMoveEvent<TerminalHeightDrag>, window, cx| {
                    let bottom_y = f32::from(event.bounds.origin.y + event.bounds.size.height);
                    let status_h = if show_status { 24.0 } else { 0.0 };
                    let raw = bottom_y - status_h - f32::from(event.event.position.y);
                    let max_h = (f32::from(window.viewport_size().height) * 0.6)
                        .max(MIN_EDITOR_TERMINAL_HEIGHT);
                    let clamped = raw.round().clamp(MIN_EDITOR_TERMINAL_HEIGHT, max_h);
                    if (this.terminal_height - clamped).abs() >= 1.0 {
                        this.terminal_height = clamped;
                        cx.notify();
                    }
                },
            ))
            .when_some(review_bar, |this, bar| this.child(bar))
            .child(tab_strip)
            .when_some(confirm_banner, |this, banner| this.child(banner))
            .child(div().flex_1().min_h_0().w_full().child(body))
            .when(terminal_open, |this| {
                this.child(
                    div()
                        .id("editor-terminal-resize-handle")
                        .h(gpui::px(5.0))
                        .w_full()
                        .flex_shrink_0()
                        .cursor_row_resize()
                        .hover(|s| s.bg(palette.accent.opacity(0.35)))
                        .on_drag(TerminalHeightDrag, |_, _, _, cx| cx.new(|_| gpui::Empty)),
                )
                .child(
                    div()
                        .h(gpui::px(term_h))
                        .w_full()
                        .flex_shrink_0()
                        .overflow_hidden()
                        .child(self.terminal_dock.clone()),
                )
            })
            .when_some(status, |this, bar| this.child(bar));

        let tab_ctx_menu = render_tab_context_menu(self, window, cx);
        let viewport_w = f32::from(window.viewport_size().width);
        let can_drag_rail =
            !sidebar_collapsed && viewport_w >= if is_docked { 880.0 } else { 520.0 };

        h_flex()
            .id("editor-view-root")
            .size_full()
            .relative()
            .bg(palette.window)
            .text_color(palette.text_primary)
            .overflow_hidden()
            .child(crate::popover::bounds_tracker(self.root_bounds.clone()))
            .on_drag_move::<SplitterDrag>(cx.listener(|this, event, _, cx| {
                this.handle_rail_drag(event, cx);
            }))
            .on_drop::<SplitterDrag>(cx.listener(|this, _, _, cx| {
                this.finish_rail_drag(cx);
            }))
            .child(self.rail.clone())
            .child({
                let rail_st = self.state.clone();
                render_vertical_splitter_with_click(
                    "splitter-editor-tool-rail",
                    SplitterKind::EditorToolRail,
                    self.drag_rail_width.is_some() && can_drag_rail,
                    palette,
                    Some(
                        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                            rail_st.update(cx, |s, cx| {
                                s.sidebar_collapsed = !s.sidebar_collapsed;
                                cx.notify();
                            });
                        },
                    ),
                )
            })
            .child(center_canvas)
            .when(is_docked, |this| this.child(self.review_popover.clone()))
            .when(is_overlay, |this| {
                this.child(
                    div()
                        .absolute()
                        .bottom_4()
                        .right_4()
                        .child(self.review_popover.clone()),
                )
            })
            .when_some(tab_ctx_menu, |this, menu| this.child(menu))
    }
}
