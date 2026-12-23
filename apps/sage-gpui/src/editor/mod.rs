//! Editor Mode root view (`EditorView`).
//!
//! Subscribes directly to `CodeTabEvent::CursorChanged` for status-bar cursor coordinates, so
//! cursor moves do not fan out through `WorkbenchState::notify()`.

mod code_tab;
mod code_tab_bar;
mod code_tab_find;
mod code_tab_io;
mod code_tab_place;
mod code_tab_sync;
pub(crate) mod diff_inline;
pub mod diff_model;
pub(crate) mod diff_render;
pub mod diff_surface;
mod diff_tab;
pub mod dir_tree;
mod frame;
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
mod tab_strip;
mod view_tabs;
#[cfg(test)]
mod w8_editor_tests;

use std::collections::{HashMap, HashSet};

use gpui::{Context, Entity, Subscription, Window, prelude::*};
use sage_git::diff::GitDiffScope;

use crate::settings::SettingsView;
use crate::state::WorkbenchState;
use crate::terminal::TerminalDock;

use self::code_tab::CodeTabView;
pub use self::code_tab::format_line_ending_label;
pub use self::code_tab_io::resolve_post_save_dirty;
use self::diff_tab::DiffTabView;
pub use self::dir_tree::select_visible_refresh_subtree;
use self::frame::PANEL_DEFAULT_HEIGHT_PX;
use self::image_tab::ImageTabView;
use self::rail::{EditorRail, EditorRailEvent};
use self::rail_search_model::SearchJumpTarget;
use self::review_popover::ReviewPopover;
pub use self::status_bar::welcome_modified_files;

pub struct EditorView {
    pub state: Entity<WorkbenchState>,
    rail: Entity<EditorRail>,
    terminal_dock: Entity<TerminalDock>,
    review_popover: Entity<ReviewPopover>,
    code_tabs: HashMap<String, (Entity<CodeTabView>, Subscription)>,
    image_tabs: HashMap<String, Entity<ImageTabView>>,
    diff_tabs: HashMap<String, Entity<DiffTabView>>,
    settings_view: Option<Entity<SettingsView>>,
    pub(super) confirm_close_tab: Option<String>,
    pub(super) hovered_tab: Option<String>,
    pub(super) tab_context_menu: Option<crate::file_actions::FileContextMenuTarget>,
    pub(super) root_bounds: crate::popover::BoundsCell,
    pending_jump: Option<SearchJumpTarget>,
    pending_diff_scope: Option<(String, Option<GitDiffScope>)>,
    active_line_col: (usize, usize),
    drag_rail_width: Option<f32>,
    panel_height: f32,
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
            EditorRailEvent::JumpToMatch(target) => {
                this.pending_jump = Some(target.clone());
                cx.notify();
            }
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
            settings_view: None,
            confirm_close_tab: None,
            hovered_tab: None,
            tab_context_menu: None,
            root_bounds: std::rc::Rc::new(std::cell::Cell::new(None)),
            pending_jump: None,
            pending_diff_scope: None,
            active_line_col: (1, 1),
            drag_rail_width: None,
            panel_height: PANEL_DEFAULT_HEIGHT_PX,
            _subs: vec![state_sub, rail_sub, bounds_sub],
        }
    }

    pub(crate) fn close_active_tab(&mut self, cx: &mut Context<Self>) {
        if let Some(tab_id) = self.state.read(cx).active_editor_tab_id.clone() {
            self.request_close_tab(tab_id, cx);
        }
    }

    fn prune_closed_tabs(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let open_ids = state.editor_tabs_with_live_views();
        let shown_ids: HashSet<String> = state.editor_tabs.iter().map(|t| t.id.clone()).collect();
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
            self.settings_view = None;
        }
        if let Some(hovered) = &self.hovered_tab
            && !shown_ids.contains(hovered)
        {
            self.hovered_tab = None;
        }
        if let Some(pending) = &self.confirm_close_tab
            && !shown_ids.contains(pending)
        {
            self.confirm_close_tab = None;
        }
    }
}
