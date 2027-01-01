use gpui::{AnyElement, App, Context, Entity, StyleRefinement, Window, prelude::*};

use lsp_types::Position;
use sage_domain::resource::ResourceRef;

use sage_gpui_core::state::{
    EditorSideAt, EditorTab, EditorTabKind, ShownEditorSide, editor_tab_id,
};
use sage_gpui_core::theme::SagePalette;

use super::DiffPlace;
use super::code_document::{CodeDocument, DocumentEvent, MovedFile};
use super::code_options::shows_side_by_side;
use super::code_tab::{CodeTabEvent, CodeTabView};
use super::code_tab_bar::language_name;
use super::diff_tab::DiffTabView;
use super::image_tab::{ImageTabView, image_format_for_path, image_format_label};
use super::rail_git_branches::BranchAction;
use super::rail_search_model::SearchJumpTarget;
use super::sides::SideTab;
use super::status_bar::{ActiveTabMeta, render_empty_state};
use super::welcome::render_welcome;
use super::{EditorView, MAX_LIVE_CLEAN_VIEWS};
use sage_gpui_core::ui::cached_unless_screen_reader;

pub(super) const MAX_UNFINISHED_REVIEWS: usize = 32;
pub(super) const MAX_TEXT_WITH_SYNTAX_TREES: usize = 256 * 1024;
pub(super) const MAX_SHOWN_SIDES: usize = 2;

const fn shows_changes(kind: &EditorTabKind) -> bool {
    matches!(
        kind,
        EditorTabKind::Diff { .. } | EditorTabKind::Review { .. }
    )
}

impl EditorView {
    pub(super) fn touch_tab(&mut self, tab_id: &str) {
        if self.tab_lru_seq == 0 || self.tab_last_used.get(tab_id) != Some(&self.tab_lru_seq) {
            self.tab_lru_seq = self.tab_lru_seq.wrapping_add(1);
            self.tab_last_used
                .insert(tab_id.to_owned(), self.tab_lru_seq);
        }
    }

    pub(super) fn enforce_live_view_budget(&mut self, cx: &mut Context<Self>) {
        let asleep = self.editor_asleep;
        let budget = if asleep { 0 } else { MAX_LIVE_CLEAN_VIEWS };
        let visible = if asleep {
            [None, None]
        } else {
            self.state.read(cx).visible_active_side_tabs()
        };
        let keys: Vec<_> = self
            .code_tabs
            .keys()
            .chain(self.diff_tabs.keys())
            .chain(self.image_tabs.keys())
            .cloned()
            .collect();
        let (mut clean, mut evictable) = (0usize, Vec::new());
        for key in keys {
            if self.is_live_view_dirty(&key, cx) {
                continue;
            }
            clean += 1;
            let keep = !asleep && key.1 == EditorTab::REVIEW_ID
                || visible.iter().flatten().any(|v| v == &key);
            if !keep {
                evictable.push((self.tab_last_used.get(&key.1).copied().unwrap_or(0), key));
            }
        }
        if clean <= budget {
            return;
        }
        evictable.sort_by_key(|(s, k)| (*s, k.1.clone(), k.0 as u8));
        for (_, key) in evictable.into_iter().take(clean - budget) {
            self.evict_live_view(&key, cx);
        }
    }

    pub(super) fn select_tab(&self, at: EditorSideAt, tab_id: String, cx: &mut Context<Self>) {
        self.state
            .update(cx, |st, cx| st.pick_editor_tab(at, tab_id, cx));
    }

    fn active_tab(&self, cx: &App) -> Option<SideTab> {
        let state = self.state.read(cx);
        let tab_id = state.active_editor_tab_id.clone()?;
        Some((state.active_editor_side(), tab_id))
    }

    pub(super) fn active_code_view(&self, cx: &App) -> Option<Entity<CodeTabView>> {
        self.code_tabs
            .get(&self.active_tab(cx)?)
            .map(|(v, _)| v.clone())
    }

    pub(super) fn active_diff_view(&self, cx: &App) -> Option<Entity<DiffTabView>> {
        self.diff_tabs.get(&self.active_tab(cx)?).cloned()
    }

    pub(super) fn active_document(&self, cx: &App) -> Option<Entity<CodeDocument>> {
        let (project, file) = self.state.read(cx).active_editor_file()?;
        self.document_of(&editor_tab_id("file", project, file).0, cx)
    }

    pub(super) fn document_of(&self, tab_id: &str, cx: &App) -> Option<Entity<CodeDocument>> {
        [EditorSideAt::Left, EditorSideAt::Right]
            .into_iter()
            .find_map(|at| self.code_tabs.get(&(at, tab_id.to_owned())))
            .map(|(view, _)| view.read(cx).document.clone())
    }

    pub(super) fn show_center(&self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.show_editor_code();
            cx.notify();
        });
    }

    pub fn run_branch_action(
        &mut self,
        root_id: String,
        action: BranchAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rail
            .update(cx, |r, cx| r.run_branch_action(root_id, action, window, cx));
    }

    pub fn jump_to_line(&mut self, line: usize, cx: &mut Context<Self>) {
        self.show_center(cx);
        let st = self.state.read(cx);
        let active = st.active_editor_tab_id.as_deref();
        let diff = st
            .editor_tabs
            .iter()
            .find(|t| Some(t.id.as_str()) == active && shows_changes(&t.kind))
            .and_then(|t| t.kind.project_resource());
        let Some((pid, res)) = diff else {
            self.pending_jump = Some(SearchJumpTarget {
                line,
                ..Default::default()
            });
            return cx.notify();
        };
        let (pid, res) = (pid.to_owned(), res.clone());
        self.state.update(cx, |st, cx| {
            if st.open_file_tab_for_project(pid, res.clone(), cx) {
                st.editor_pending_line =
                    Some((res, Some(Position::new(line.saturating_sub(1) as u32, 0))));
            }
        });
    }

    fn code_view(
        &mut self,
        at: EditorSideAt,
        tab: &EditorTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<CodeTabView>> {
        let key: SideTab = (at, tab.id.clone());
        self.drop_syntax_trees_of_old_tabs(&key, cx);
        self.tell_server_of_returned_tab(&key, cx);
        if let Some((view, _)) = self.code_tabs.get(&key) {
            return Some(view.clone());
        }
        let (project_id, resource) = tab.kind.project_resource()?;
        let (project_id, resource) = (project_id.to_owned(), resource.clone());
        let state = self.state.clone();
        let document = self.document_of(&tab.id, cx).unwrap_or_else(|| {
            let parked = self.parked_undo_history.take(&tab.id);
            let id = tab.id.clone();
            let doc =
                cx.new(|cx| CodeDocument::new(state.clone(), id, project_id, resource, parked, cx));
            cx.subscribe(&doc, |this, _, event: &DocumentEvent, cx| {
                if let DocumentEvent::SavedAs(moved) = event {
                    this.keep_view_of_moved_file(moved, cx);
                }
            })
            .detach();
            doc
        });
        let view = cx.new(|cx| CodeTabView::new(state, at, document, window, cx));
        let events = cx.subscribe(&view, |this, view, event: &CodeTabEvent, cx| match event {
            CodeTabEvent::CursorChanged => cx.notify(),
            CodeTabEvent::Focused => this.use_side(view.read(cx).side, cx),
        });
        self.code_tabs.insert(key, (view.clone(), events));
        Some(view)
    }

    pub(super) fn keep_view_of_moved_file(&mut self, moved: &MovedFile, cx: &mut Context<Self>) {
        let MovedFile {
            project_id,
            from,
            to,
        } = moved;
        let old_id = editor_tab_id("file", project_id, from).0;
        let new_id = editor_tab_id("file", project_id, to).0;
        let state = self.state.read(cx);
        let stayed = state.every_editor_tab().any(|tab| tab.id == old_id);
        let overwritten = self.document_of(&new_id, cx);
        if stayed || overwritten.is_some_and(|document| document.read(cx).dirty) {
            return;
        }
        self.code_tabs.retain(|(_, id), _| *id != new_id);
        if let Some(document) = self.document_of(&old_id, cx) {
            document.update(cx, |document, cx| {
                document.follow_moved_file(new_id.clone(), to.clone(), cx);
            });
        }
        for at in [EditorSideAt::Left, EditorSideAt::Right] {
            if let Some((view, events)) = self.code_tabs.remove(&(at, old_id.clone())) {
                view.update(cx, |view, cx| {
                    super::code_tab_bar::follow_moved_file_view(view, project_id, to, cx);
                });
                self.code_tabs.insert((at, new_id.clone()), (view, events));
            }
        }
    }

    fn show_reviewed_file(
        &mut self,
        key: &SideTab,
        file: &ResourceRef,
        window: &Window,
        cx: &mut App,
    ) -> bool {
        let settings = &self.state.read(cx).editor_settings;
        let mut split_mode = shows_side_by_side(settings);
        if let Some(view) = self.diff_tabs.get(key).cloned() {
            let left = view.read(cx);
            split_mode = left.split_mode;
            if left.resource == *file {
                return split_mode;
            }
            let side = &self.side_focus[key.0 as usize];
            let stays_on_bar = window.last_input_was_keyboard()
                && side.contains_focused(window, cx)
                && !side.is_focused(window)
                && !left.focus.contains_focused(window, cx);
            if !stays_on_bar {
                self.focused_diff_tab.take_if(|tab| tab == key);
            }
            self.diff_tabs.remove(key);
            self.keep_unfinished_review(view, cx);
        }
        if key.1 == EditorTab::REVIEW_ID
            && let Some(index) = self.unfinished_reviews.iter().position(|(chat, view)| {
                self.review_chat.as_ref() == Some(chat) && view.read(cx).resource == *file
            })
        {
            let (_, back) = self.unfinished_reviews.remove(index);
            back.update(cx, |view, _| view.in_unfinished_reviews = false);
            self.diff_tabs.insert(key.clone(), back);
        }
        split_mode
    }

    pub(super) fn keep_unfinished_review(&mut self, view: Entity<DiffTabView>, cx: &mut App) {
        if let Some(chat) = &self.review_chat
            && view.read(cx).is_unfinished(cx)
        {
            view.update(cx, |view, _| view.in_unfinished_reviews = true);
            self.unfinished_reviews.push((chat.clone(), view));
            let over = self
                .unfinished_reviews
                .len()
                .saturating_sub(MAX_UNFINISHED_REVIEWS);
            self.unfinished_reviews.drain(..over);
        }
    }

    pub(super) fn side_body(
        &mut self,
        side: &ShownEditorSide,
        palette: SagePalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, ActiveTabMeta) {
        let shown = side.active_tab_id.as_ref();
        let Some(tab) = shown.and_then(|id| side.tabs.iter().find(|tab| &tab.id == id)) else {
            self.pending_jump = None;
            return (
                render_empty_state(&self.state, palette, cx),
                ActiveTabMeta::default(),
            );
        };
        let jump = self.pending_jump.take_if(|_| side.is_active);
        if side.is_active && !shows_changes(&tab.kind) {
            self.focused_diff_tab = None;
        }
        let (state, full_size) = (self.state.clone(), StyleRefinement::default().size_full());
        let key: SideTab = (side.at, tab.id.clone());
        self.editor_asleep = false;
        self.touch_tab(&tab.id);
        let result = match &tab.kind {
            EditorTabKind::File {
                project_id,
                resource,
                ..
            } => {
                if let Some(format) = image_format_for_path(&resource.relative_path) {
                    let (pid, res) = (project_id.clone(), resource.clone());
                    let view = self.image_tabs.entry(key).or_insert_with(|| {
                        cx.new(|cx| ImageTabView::new(state, pid, res, format, cx))
                    });
                    let meta = ActiveTabMeta {
                        language: Some(image_format_label(format).into()),
                        ..Default::default()
                    };
                    (view.clone().into_any_element(), meta)
                } else if let Some(view) = self.code_view(side.at, tab, window, cx) {
                    if let Some(target) = jump {
                        let code = view.clone();
                        window.defer(cx, move |w, cx| {
                            code.update(cx, |c, cx| c.go_to_match(target, w, cx))
                        });
                    }
                    let code = view.read(cx);
                    let is_open = code.document.read(cx).load_error.is_none();
                    let meta = ActiveTabMeta {
                        language: Some(language_name(code.language()).into()),
                        line_ending: is_open.then(|| code.line_ending_label(cx)),
                        encoding: code.document.read(cx).encoding.name(),
                        indent: Some((code.options.tab_size, code.options.insert_spaces)),
                        line_col: Some(code.cursor_line_col()),
                    };
                    (cached_unless_screen_reader(view, full_size, window), meta)
                } else {
                    (gpui::Empty.into_any_element(), ActiveTabMeta::default())
                }
            }
            EditorTabKind::Diff {
                project_id,
                resource,
                ..
            }
            | EditorTabKind::Review {
                project_id,
                resource,
            } => {
                let mut split_mode = self.show_reviewed_file(&key, resource, window, cx);
                let parked = (!self.diff_tabs.contains_key(&key))
                    .then(|| self.parked_diff_places.remove(&key))
                    .flatten();
                if key.1 != EditorTab::REVIEW_ID
                    && let Some(saved_split) = parked.as_ref().and_then(|p| p.split_mode)
                {
                    split_mode = saved_split;
                }
                let pending = self.pending_diff_scope.take_if(|(id, _)| *id == tab.id);
                let scope = match &tab.kind {
                    EditorTabKind::Diff {
                        compared: Some(c), ..
                    } => Some(c.scope()),
                    _ => match (pending, parked) {
                        (Some((_, s)), _) => s,
                        (None, Some(p)) => p.scope,
                        (None, None) => {
                            let is_copy = state.read(cx).was_moved_or_split(&tab.id);
                            is_copy
                                .then(|| {
                                    self.diff_tabs
                                        .get(&(key.0.other(), key.1.clone()))
                                        .and_then(|v| v.read(cx).scope.clone())
                                        .or_else(|| {
                                            self.parked_diff_places
                                                .get(&(key.0.other(), key.1.clone()))
                                                .and_then(|p| p.scope.clone())
                                        })
                                })
                                .flatten()
                        }
                    },
                };
                let (id, pid, res) = (tab.id.clone(), project_id.clone(), resource.clone());
                let initial = DiffPlace {
                    scope,
                    split_mode: Some(split_mode),
                };
                let view = self.diff_tabs.entry(key.clone()).or_insert_with(|| {
                    cx.new(|cx| DiffTabView::new(state, side.at, id, pid, res, initial, window, cx))
                });
                if side.is_active && self.focused_diff_tab.as_ref() != Some(&key) {
                    let focus = view.read(cx).focus.clone();
                    if !focus.contains_focused(window, cx) {
                        focus.focus(window, cx);
                    }
                    self.focused_diff_tab = Some(key);
                }
                (
                    cached_unless_screen_reader(view.clone(), full_size, window),
                    ActiveTabMeta::default(),
                )
            }
            EditorTabKind::Welcome => (
                render_welcome(&self.state, palette, cx),
                ActiveTabMeta::default(),
            ),
            EditorTabKind::Settings => {
                let make_options = self.slots.make_options.clone();
                let slot = self
                    .settings_tab
                    .get_or_insert_with(|| make_options(state, window, cx));
                (
                    slot.view.clone().into_any_element(),
                    ActiveTabMeta::default(),
                )
            }
        };
        self.enforce_live_view_budget(cx);
        result
    }
}
