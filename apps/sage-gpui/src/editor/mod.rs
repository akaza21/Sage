//! Editor Mode root view (`EditorView`).
//!
//! Subscribes directly to `CodeTabEvent::CursorChanged` for status-bar cursor coordinates, so
//! cursor moves do not fan out through `WorkbenchState::notify()`.

mod active_code;
mod auto_save;
mod change_marks;
mod change_peek;
mod change_peek_view;
mod close_question;
mod code_document;
mod code_options;
mod code_tab;
mod code_tab_bar;
mod code_tab_find;
mod code_tab_find_view;
mod code_tab_follow;
mod code_tab_io;
mod code_tab_keys;
mod code_tab_place;
mod code_tab_sync;
pub mod cursor_highlights;
mod diff_blocks;
pub(crate) mod diff_inline;
mod diff_layout;
pub mod diff_model;
pub(crate) mod diff_render;
mod diff_runs;
pub mod diff_surface;
pub(crate) mod diff_syntax;
pub(crate) mod diff_tab;
pub mod dir_tree;
mod file_menu;
mod file_options;
mod frame;
pub mod git_rules;
pub mod image_tab;
pub(crate) mod line_comment;
mod marks_lane;
mod menu_commands;
mod original_request;
mod path_bar;
mod rail;
mod rail_activity;
mod rail_explorer;
mod rail_explorer_crud;
mod rail_explorer_keys;
mod rail_explorer_move;
mod rail_explorer_view;
mod rail_git;
mod rail_git_agent_marks;
mod rail_git_branches;
mod rail_git_chrome;
mod rail_git_commit;
mod rail_git_discard;
mod rail_git_graph;
mod rail_git_graph_lanes;
mod rail_git_graph_rows;
mod rail_git_graph_view;
mod rail_git_groups;
mod rail_git_keys;
mod rail_git_menus;
mod rail_git_merge_message;
mod rail_git_ops;
mod rail_git_questions;
mod rail_git_repositories;
mod rail_git_row_actions;
mod rail_git_rows;
mod rail_git_sections;
mod rail_git_stashes;
pub mod rail_git_tree;
mod rail_git_worktree_rows;
mod rail_git_worktrees;
mod rail_outline;
mod rail_pull_request;
mod rail_pull_request_files;
mod rail_rows;
mod rail_search;
mod rail_search_filters;
pub mod rail_search_model;
mod rail_search_replace;
pub mod rail_search_results;
mod rail_search_rows;
mod rail_search_view;
mod rail_timeline;
mod relative_numbers;
pub mod review_bar;
mod review_parts;
mod review_popover;
mod save_as;
mod side_actions;
mod sides;
mod status_bar;
pub mod symbols;
mod tab_drag;
mod tab_strip;
mod unsaved_copy;
mod view_tabs;
#[cfg(test)]
mod w8_editor_tests;
mod welcome;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{Context, Entity, FocusHandle, Pixels, ScrollHandle, Subscription, Window, prelude::*};
use sage_git::diff::GitDiffScope;

use crate::popover::BoundsCell;
use crate::settings::EditorOptions;
use crate::state::{EditorSideAt, EditorTab, TabLanding, WorkbenchState};
use crate::terminal::TerminalDock;

pub(crate) use self::active_code::ActiveCode;
use self::close_question::ClosingTabs;
pub(crate) use self::code_document::FileChange;
use self::code_tab::CodeTabView;
pub use self::code_tab_io::resolve_post_save_dirty;
pub(crate) use self::code_tab_keys::{
    CODE_EDITOR_KEY_CONTEXT, CloseFindBar, FindInFile, FindNext, FindPrevious, GoToLine,
    GoToSymbol, ReplaceAllInFile, ReplaceInFile, SaveFile,
};
use self::diff_tab::DiffTabView;
pub use self::dir_tree::select_visible_refresh_subtree;
pub use self::file_options::{PickFileOption, format_line_ending_label};
use self::frame::{OpenSides, PANEL_DEFAULT_HEIGHT_PX};
use self::image_tab::ImageTabView;
pub use self::menu_commands::EditorCommand;
pub(crate) use self::rail::SIDE_BAR_KEY_CONTEXT;
use self::rail::{EditorRail, EditorRailEvent};
pub(crate) use self::rail_activity::move_side_bar_label;
pub(crate) use self::rail_explorer::{
    CopyFile, CopyFilePath, CutFile, DeleteEntry, OpenToTheSide, PasteFile, RenameFile, RevealFile,
};
pub(crate) use self::rail_git_branches::BranchAction;
pub(crate) use self::rail_search::SEARCH_KEY_CONTEXT;
use self::rail_search_model::SearchJumpTarget;
use self::review_popover::ReviewPopover;
pub use self::sides::RunSideCommand;
use self::sides::{SideTab, keep_comments_of_joined_tabs, keep_views_of_moved_tabs};
pub use self::status_bar::SwitchBranch;
pub use self::status_bar::welcome_modified_files;
use crate::file_actions::FileMenu;

type TabInView = (Option<String>, Option<usize>, bool, Pixels);

pub struct EditorView {
    pub state: Entity<WorkbenchState>,
    rail: Entity<EditorRail>,
    terminal_dock: Entity<TerminalDock>,
    review_popover: Entity<ReviewPopover>,
    code_tabs: HashMap<SideTab, (Entity<CodeTabView>, Subscription)>,
    recent_code_tabs: Vec<SideTab>,
    image_tabs: HashMap<SideTab, Entity<ImageTabView>>,
    diff_tabs: HashMap<SideTab, Entity<DiffTabView>>,
    unfinished_reviews: Vec<(String, Entity<DiffTabView>)>,
    review_chat: Option<String>,
    settings_tab: Option<Entity<EditorOptions>>,
    closing_tabs: Option<ClosingTabs>,
    question_focus: FocusHandle,
    pub(super) hovered_tab: Option<SideTab>,
    side_menu_open: bool,
    side_menu_button: BoundsCell,
    side_focus: [FocusHandle; 2],
    keyboard_side: EditorSideAt,
    is_side_width_dragged: bool,
    tab_landing: Option<TabLanding>,
    tab_scroll: [ScrollHandle; 2],
    tab_in_view: [Rc<RefCell<TabInView>>; 2],
    focus_requests: u64,
    file_menu: Option<FileMenu>,
    pub(super) root_bounds: crate::popover::BoundsCell,
    pending_jump: Option<SearchJumpTarget>,
    pending_diff_scope: Option<(String, Option<GitDiffScope>)>,
    focused_diff_tab: Option<SideTab>,
    drawn_focus: Option<FocusHandle>,
    open_sides: OpenSides,
    side_bar_steps_aside: bool,
    hidden_line_numbers: Option<&'static str>,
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
        let rail = cx.new(|cx| EditorRail::new(state.clone(), terminal_dock.clone(), window, cx));
        let review_popover = cx.new(|cx| ReviewPopover::new(state.clone(), window, cx));
        let state_sub = cx.observe_in(&state, window, |this, _, window, cx| {
            this.prune_closed_tabs(window, cx);
            this.keep_one_side_open(window, cx);
            cx.notify();
        });
        let rail_sub = cx.subscribe(&rail, |this, _, ev: &EditorRailEvent, cx| match ev {
            EditorRailEvent::OpenFileMenu(menu) => {
                this.file_menu = Some(menu.clone());
                cx.notify();
            }
            EditorRailEvent::FileMoved(moved) => this.keep_view_of_moved_file(moved, cx),
            EditorRailEvent::JumpToLine(line) => this.jump_to_line(*line, cx),
            EditorRailEvent::JumpToMatch(target) => this.jump_to_match(target.clone(), cx),
            EditorRailEvent::OpenScopedDiff(resource, scope) => {
                let res = resource.clone();
                let sc = scope.clone();
                let state = this.state.read(cx);
                let at = state.active_editor_side();
                let pid = state.active_project.as_ref().map(|p| p.id.clone());
                if let Some(pid) = pid {
                    let tab_id = format!("diff:{pid}:{}:{}", res.root_id, res.relative_path);
                    if let Some(existing) = this.diff_tabs.get(&(at, tab_id.clone())).cloned() {
                        existing.update(cx, |d, cx| d.set_scope(sc, cx));
                    } else {
                        this.pending_diff_scope = Some((tab_id, sc));
                    }
                    this.state.update(cx, |st, cx| st.open_diff_tab(res, cx));
                }
            }
        });
        let bounds_sub = cx.observe_window_bounds(window, |this, window, cx| {
            this.keep_one_side_open(window, cx);
            cx.notify();
        });
        Self {
            state,
            rail,
            terminal_dock,
            review_popover,
            code_tabs: HashMap::new(),
            recent_code_tabs: Vec::new(),
            image_tabs: HashMap::new(),
            diff_tabs: HashMap::new(),
            unfinished_reviews: Vec::new(),
            review_chat: None,
            settings_tab: None,
            closing_tabs: None,
            question_focus: cx.focus_handle(),
            hovered_tab: None,
            side_menu_open: false,
            side_menu_button: BoundsCell::default(),
            side_focus: [cx.focus_handle(), cx.focus_handle()],
            keyboard_side: EditorSideAt::Left,
            is_side_width_dragged: false,
            tab_landing: None,
            tab_scroll: Default::default(),
            tab_in_view: Default::default(),
            focus_requests: 0,
            file_menu: None,
            root_bounds: Rc::new(std::cell::Cell::new(None)),
            pending_jump: None,
            pending_diff_scope: None,
            focused_diff_tab: None,
            drawn_focus: None,
            open_sides: OpenSides::default(),
            side_bar_steps_aside: false,
            hidden_line_numbers: None,
            drag_rail_width: None,
            panel_height: PANEL_DEFAULT_HEIGHT_PX,
            _subs: vec![state_sub, rail_sub, bounds_sub],
        }
    }

    pub(crate) fn jump_to_match(&mut self, target: SearchJumpTarget, cx: &mut Context<Self>) {
        self.pending_jump = Some(target);
        cx.notify();
    }

    pub(crate) fn close_active_tab(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if let Some(tab_id) = state.active_editor_tab_id.clone() {
            self.request_close_tabs(state.active_editor_side(), vec![tab_id], cx);
        }
    }

    fn prune_closed_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tabs = &self.state.read(cx).editor_tabs;
        let is_asked = |closing: &ClosingTabs| tabs.iter().any(|tab| tab.id == closing.asked);
        if !self.closing_tabs.as_ref().is_none_or(is_asked) {
            self.end_close_question(cx);
        }
        let state = self.state.read(cx);
        let review = state.editor_review.session.as_ref();
        let review_chat = review.map(|review| &review.chat_id);
        if self.review_chat.as_ref() != review_chat {
            let next_chat = review_chat.cloned();
            let is_review = |tab: &SideTab| tab.1 == EditorTab::REVIEW_ID;
            let left: Vec<_> = self.diff_tabs.extract_if(|tab, _| is_review(tab)).collect();
            self.focused_diff_tab.take_if(|tab| is_review(tab));
            if next_chat.is_some() {
                for (_, view) in left {
                    self.keep_unfinished_review(view, cx);
                }
            } else {
                let ended = self.review_chat.as_ref();
                self.unfinished_reviews
                    .retain(|(chat, _)| Some(chat) != ended);
            }
            self.review_chat = next_chat;
        }
        let diffs = self.diff_tabs.iter();
        let unfinished = diffs
            .filter(|(_, view)| view.read(cx).is_unfinished(cx))
            .map(|((_, tab_id), _)| tab_id.clone())
            .collect();
        let open = state.editor_tabs_with_live_views(&unfinished);
        let at = state.active_editor_side();
        let is_open = |tab: &SideTab| open.contains(tab);
        self.side_menu_open &= !state.editor_tabs.is_empty() && at == self.keyboard_side;
        self.hovered_tab.take_if(|tab| !is_open(tab));
        keep_views_of_moved_tabs(&mut self.code_tabs, is_open, |(view, _), at| {
            view.update(cx, |view, _| view.side = at);
        });
        keep_views_of_moved_tabs(&mut self.image_tabs, is_open, |_, _| {});
        keep_comments_of_joined_tabs(&mut self.diff_tabs, is_open, window, cx);
        keep_views_of_moved_tabs(&mut self.diff_tabs, is_open, |_, _| {});
        self.code_tabs.retain(|tab, _| is_open(tab));
        self.diff_tabs.retain(|tab, _| is_open(tab));
        self.image_tabs.retain(|tab, view| {
            let keep = is_open(tab);
            if !keep {
                view.update(cx, |image, cx| image.clear_image(cx));
            }
            keep
        });
        if !open.iter().any(|(_, id)| id == "settings") {
            self.settings_tab = None;
        }
    }
}
