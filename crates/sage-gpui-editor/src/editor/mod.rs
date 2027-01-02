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
mod code_tab_state;
mod code_tab_sync;
pub mod cursor_highlights;
mod diff_blocks;
pub(crate) mod diff_inline;
mod diff_layout;
pub mod diff_tab;
mod file_menu;
mod file_options;
mod found_indent;
mod frame;
pub mod image_tab;
mod live_views;
pub mod markdown_preview;
mod marks_lane;
mod menu_commands;
mod original_request;
mod own_numbers;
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
mod rail_git_worktree_rows;
mod rail_git_worktrees;
mod rail_outline;
mod rail_pull_request;
mod rail_pull_request_files;
mod rail_rows;
mod rail_search;
mod rail_search_filters;
mod rail_search_replace;
pub mod rail_search_results;
pub use sage_gpui_core::diff::{
    comment_box, diff_model, diff_render, diff_runs, diff_shared, diff_surface, diff_syntax,
    line_comment,
};
pub use sage_gpui_core::editor_shared::{dir_tree, git_rules, rail_git_tree, rail_search_model};
mod rail_search_rows;
mod rail_search_view;
mod rail_timeline;
pub mod review_bar;
mod review_parts;
mod review_popover;
mod save_as;
mod side_actions;
mod sides;
mod slots;
mod status_bar;
pub mod symbols;
mod tab_drag;
mod tab_strip;
mod unsaved_copy;
mod view_tabs;
mod welcome;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    Context, Entity, FocusHandle, Pixels, ScrollHandle, Subscription, Task, Window, prelude::*,
};
use sage_domain::chat::WorkbenchWindowMode;
use sage_git::diff::GitDiffScope;

use sage_gpui_core::popover::BoundsCell;
use sage_gpui_core::state::{EditorSideAt, EditorTab, TabLanding, WorkbenchState, editor_tab_id};
use sage_gpui_core::terminal::TerminalDock;
use sage_gpui_core::terminal::problems::{ProblemsEvent, apply_problem_jump};

pub use self::active_code::ActiveCode;
use self::close_question::ClosingTabs;
pub use self::code_document::FileChange;
use self::code_tab::CodeTabView;
pub use self::code_tab_keys::{
    FindInFile, GoToLine, GoToSymbol, ReplaceAllInFile, ReplaceInFile, SaveFile,
};
use self::code_tab_state::ParkedUndoMap;
use self::diff_tab::DiffTabView;
pub use self::dir_tree::select_visible_refresh_subtree;
pub use self::file_options::{FileChoice, PickFileOption, format_line_ending_label};
use self::frame::OpenSides;
use self::image_tab::ImageTabView;
pub use self::markdown_preview::{
    MARKDOWN_PREVIEW_MAX_BYTES, MarkdownPreviewLink, MarkdownShortcut,
    classify_markdown_preview_link, is_markdown_path, match_markdown_shortcut,
    resolve_markdown_preview_image_target,
};
pub use self::menu_commands::EditorCommand;
pub use self::rail::SIDE_BAR_KEY_CONTEXT;
use self::rail::{EditorRail, EditorRailEvent};
pub use self::rail_activity::move_side_bar_label;
pub use self::rail_explorer::{
    CopyFile, CopyFilePath, CutFile, DeleteEntry, OpenToTheSide, PasteFile, RenameFile, RevealFile,
};
pub use self::rail_git_agent_marks::{
    FileEditAttribution, HUMAN_EDIT_MTIME_GRACE_MS, classify_file_edit_attribution,
};
pub use self::rail_git_branches::BranchAction;
use self::rail_search_model::SearchJumpTarget;
pub use self::review_parts::BACK_TO_AGENT_LABEL;
use self::review_popover::ReviewPopover;
pub use self::sides::RunSideCommand;
use self::sides::{SideTab, keep_comments_of_joined_tabs, keep_views_of_moved_tabs};
pub use self::slots::{
    EditorChatHasKeyboard, EditorChatRender, EditorChatSlot, EditorDiagramRender,
    EditorDiagramSpec, EditorViewSlots,
};
pub use self::status_bar::{SwitchBranch, welcome_modified_files};
use sage_gpui_core::file_actions::FileMenu;

pub const MAX_LIVE_CLEAN_VIEWS: usize = 10;

#[derive(Clone, Default)]
pub(super) struct DiffPlace {
    pub(super) scope: Option<GitDiffScope>,
    pub(super) split_mode: Option<bool>,
}

type TabInViewSlot = Rc<RefCell<(Option<String>, Option<usize>, bool, Pixels)>>;

pub struct EditorView {
    pub state: Entity<WorkbenchState>,
    rail: Entity<EditorRail>,
    terminal_dock: Entity<TerminalDock>,
    review_popover: Entity<ReviewPopover>,
    slots: EditorViewSlots,
    code_tabs: HashMap<SideTab, (Entity<CodeTabView>, Subscription)>,
    recent_code_tabs: Vec<SideTab>,
    seen_in_visit: (u64, HashSet<SideTab>),
    image_tabs: HashMap<SideTab, Entity<ImageTabView>>,
    diff_tabs: HashMap<SideTab, Entity<DiffTabView>>,
    unfinished_reviews: Vec<(String, Entity<DiffTabView>)>,
    tab_lru_seq: u64,
    tab_last_used: HashMap<String, u64>,
    parked_undo_history: ParkedUndoMap,
    parked_diff_places: HashMap<SideTab, DiffPlace>,
    editor_asleep: bool,
    review_chat: Option<String>,
    pub(super) markdown_previews: HashSet<SideTab>,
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
    tab_in_view: [TabInViewSlot; 2],
    focus_requests: u64,
    file_menu: Option<FileMenu>,
    pending_jump: Option<SearchJumpTarget>,
    pending_diff_scope: Option<(String, Option<GitDiffScope>)>,
    focused_diff_tab: Option<SideTab>,
    drawn_focus: Option<FocusHandle>,
    open_sides: OpenSides,
    side_bar_steps_aside: bool,
    hidden_line_numbers: Option<&'static str>,
    drag_rail_width: Option<f32>,
    drag_panel_height: Option<f32>,
    side_bar_click: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EditorView {
    pub fn new(
        state: Entity<WorkbenchState>,
        terminal_dock: Entity<TerminalDock>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_slots(state, terminal_dock, EditorViewSlots::default(), window, cx)
    }

    pub fn new_with_slots(
        state: Entity<WorkbenchState>,
        terminal_dock: Entity<TerminalDock>,
        slots: EditorViewSlots,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let rail = cx.new(|cx| EditorRail::new(state.clone(), terminal_dock.clone(), window, cx));
        let chat_slot = slots.chat.clone();
        let review_popover = cx.new(|cx| ReviewPopover::new(state.clone(), chat_slot, cx));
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
                let Some(project) = &this.state.read(cx).active_project else {
                    return;
                };
                let shown = (
                    this.state.read(cx).active_editor_side(),
                    editor_tab_id("diff", &project.id, resource).0,
                );
                if let Some(view) = this.diff_tabs.get(&shown) {
                    view.update(cx, |v, cx| v.set_scope(scope.clone(), cx));
                } else {
                    this.pending_diff_scope = Some((shown.1, scope.clone()));
                }
                this.state
                    .update(cx, |s, cx| s.open_diff_tab(resource.clone(), cx));
            }
        });
        let problems_sub = cx.subscribe(&terminal_dock, |this, _, ev: &ProblemsEvent, cx| {
            let jump = apply_problem_jump(&this.state, ev, cx);
            this.jump_to_match(jump, cx);
        });
        let bounds_sub = cx.observe_window_bounds(window, |this, w, cx| {
            let width = f32::from(w.viewport_size().width);
            this.state
                .update(cx, |s, _| s.set_editor_viewport_width(width));
            this.keep_one_side_open(w, cx);
            cx.notify();
        });
        let init_w = f32::from(window.viewport_size().width);
        state.update(cx, |s, _| s.set_editor_viewport_width(init_w));
        Self {
            state,
            rail,
            terminal_dock,
            review_popover,
            slots,
            code_tabs: HashMap::new(),
            recent_code_tabs: Vec::new(),
            seen_in_visit: Default::default(),
            image_tabs: HashMap::new(),
            diff_tabs: HashMap::new(),
            unfinished_reviews: Vec::new(),
            tab_lru_seq: 0,
            tab_last_used: HashMap::new(),
            parked_undo_history: ParkedUndoMap::default(),
            parked_diff_places: HashMap::new(),
            editor_asleep: false,
            review_chat: None,
            markdown_previews: HashSet::new(),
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
            pending_jump: None,
            pending_diff_scope: None,
            focused_diff_tab: None,
            drawn_focus: None,
            open_sides: OpenSides::default(),
            side_bar_steps_aside: false,
            hidden_line_numbers: None,
            drag_rail_width: None,
            drag_panel_height: None,
            side_bar_click: None,
            _subs: vec![state_sub, rail_sub, problems_sub, bounds_sub],
        }
    }

    pub fn jump_to_match(&mut self, target: SearchJumpTarget, cx: &mut Context<Self>) {
        self.pending_jump = Some(target);
        cx.notify();
    }

    pub fn close_active_tab(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if let Some(tab_id) = state.active_editor_tab_id.clone() {
            self.request_close_tabs(state.active_editor_side(), vec![tab_id], cx);
        }
    }

    fn prune_closed_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tabs = &self.state.read(cx).editor_tabs;
        if self
            .closing_tabs
            .as_ref()
            .is_some_and(|c| !tabs.iter().any(|t| t.id == c.asked))
        {
            self.end_close_question(cx);
        }
        let review_chat = self
            .state
            .read(cx)
            .editor_review
            .session
            .as_ref()
            .map(|r| r.chat_id.clone());
        if self.review_chat != review_chat {
            self.focused_diff_tab
                .take_if(|t| t.1 == EditorTab::REVIEW_ID);
            let left: Vec<_> = self
                .diff_tabs
                .extract_if(|t, _| t.1 == EditorTab::REVIEW_ID)
                .collect();
            if review_chat.is_some() {
                left.into_iter()
                    .for_each(|(_, v)| self.keep_unfinished_review(v, cx));
            } else {
                self.unfinished_reviews
                    .retain(|(c, _)| Some(c) != self.review_chat.as_ref());
            }
            self.review_chat = review_chat;
        }
        let unfinished = self
            .diff_tabs
            .iter()
            .filter(|(_, v)| v.read(cx).is_unfinished(cx))
            .map(|((_, id), _)| id.clone())
            .collect();
        let state = self.state.read(cx);
        let open = state.editor_tabs_with_live_views(&unfinished);
        let is_open = |tab: &SideTab| open.contains(tab);
        self.side_menu_open &=
            !state.editor_tabs.is_empty() && state.active_editor_side() == self.keyboard_side;
        self.hovered_tab.take_if(|tab| !is_open(tab));
        keep_views_of_moved_tabs(&mut self.code_tabs, is_open, |(v, _), at| {
            v.update(cx, |v, _| v.side = at);
        });
        keep_views_of_moved_tabs(&mut self.image_tabs, is_open, |_, _| {});
        keep_comments_of_joined_tabs(&mut self.diff_tabs, is_open, window, cx);
        keep_views_of_moved_tabs(&mut self.diff_tabs, is_open, |v, at| {
            v.update(cx, |v, _| v.side = at);
        });
        keep_views_of_moved_tabs(&mut self.parked_diff_places, is_open, |_, _| {});
        self.code_tabs.retain(|tab, _| is_open(tab));
        self.diff_tabs.retain(|tab, _| is_open(tab));
        self.parked_diff_places.retain(|tab, _| is_open(tab));
        self.image_tabs.retain(|tab, view| {
            let keep = is_open(tab);
            if !keep {
                view.update(cx, |image, cx| image.clear_image(cx));
            }
            keep
        });
        self.tab_last_used
            .retain(|id, _| open.iter().any(|(_, open_id)| open_id == id));
        self.parked_undo_history
            .retain(|id| open.iter().any(|(_, open_id)| open_id == id));
        self.markdown_previews.retain(is_open);
        let (mode, visible) = {
            let st = self.state.read(cx);
            (st.window_mode, st.visible_active_side_tabs())
        };
        if mode == WorkbenchWindowMode::Editor {
            self.editor_asleep = false;
            for (_, id) in visible.into_iter().flatten() {
                self.touch_tab(&id);
            }
        }
        self.enforce_live_view_budget(cx);
    }
}
