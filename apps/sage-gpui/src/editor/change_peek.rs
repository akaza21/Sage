//! The small view of one change, opened from its bar beside the line numbers: which change is open,
//! and staging or undoing it.

use gpui::{AppContext as _, Context, Task, Window};
use gpui_component::ActiveTheme as _;
use gpui_component::input::Position;
use sage_domain::editor::{DiffHunk, DiffLine, FileDiff};
use sage_git::blocks::BlockAction;
use sage_git::diff::GitDiffScope;

use crate::ui::toast;

use super::code_tab::CodeTabView;
use super::code_tab_bar::file_basename;
use super::diff_model::{PreparedDiff, PreparedDiffRow};
use super::diff_runs::{first_new_line, split_runs};
use super::diff_syntax::DiffSyntax;

pub(super) struct ChangePeek {
    pub(super) change: usize,
    shown: Vec<DiffLine>,
    pub(super) rows: Vec<PreparedDiffRow>,
    pub(super) max_chars: usize,
    pub(super) syntax: DiffSyntax,
    pub(super) unstaged: Option<Vec<DiffLine>>,
    pub(super) asks_undo: bool,
}

/// The same change in the unstaged diff. `None` once it is staged, in full or in part.
fn unstaged_change(unstaged: &FileDiff, line: u32, shown: &[DiffLine]) -> Option<Vec<DiffLine>> {
    unstaged.hunks.iter().find_map(|hunk| {
        split_runs(&hunk.lines)
            .into_iter()
            .filter(|(changed, run)| *changed && first_new_line(&hunk.lines, run) == line)
            .map(|(_, run)| &hunk.lines[run])
            .find(|lines| {
                lines.len() == shown.len()
                    && lines
                        .iter()
                        .zip(shown)
                        .all(|(a, b)| a.kind == b.kind && a.text == b.text)
            })
            .map(<[_]>::to_vec)
    })
}

impl CodeTabView {
    pub(super) fn toggle_change(
        &mut self,
        change: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.peek.as_ref().is_some_and(|peek| peek.change == change) {
            self.close_peek(window, cx);
        } else {
            self.open_change(change, window, cx);
        }
    }

    pub(super) fn close_peek(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let open = self.peek.take().is_some();
        if open {
            self.editor
                .update(cx, |editor, cx| editor.focus(window, cx));
            cx.notify();
        }
        open
    }

    pub(super) fn step_change(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = self.changes.len();
        if count == 0 || self.change_action.is_some() {
            return;
        }
        let cursor = self.last_cursor.0 as u32;
        let next = match (&self.peek, forward) {
            (Some(peek), true) => (peek.change + 1) % count,
            (Some(peek), false) => (peek.change + count - 1) % count,
            (None, true) => {
                let after = self.changes.iter().position(|change| change.line > cursor);
                after.unwrap_or(0)
            }
            (None, false) => {
                let before = self.changes.iter().rposition(|change| change.line < cursor);
                before.unwrap_or(count - 1)
            }
        };
        let bars = self.gutter_decorations.get_ranges(cx);
        if let Some(line) = self.change_line_now(next, &bars, cx) {
            self.editor.update(cx, |editor, cx| {
                editor.set_cursor_position(Position::new(line, 0), window, cx);
            });
        }
        self.open_change(next, window, cx);
    }

    fn open_change(&mut self, change: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((marked, hunk)) = self.changes.get(change).and_then(|marked| {
            let diff = self.document.read(cx).last_diff.as_ref()?;
            Some((marked, diff.hunks.get(marked.hunk)?.clone()))
        }) else {
            return;
        };
        if self.change_action.is_some() {
            return;
        }
        let (line, run) = (marked.line, marked.lines.clone());
        let document = self.document.read(cx);
        let (project_id, resource) = (document.project_id.clone(), document.resource.clone());
        let runtime = self.state.read(cx).runtime.clone();
        let theme = cx.theme().highlight_theme.clone();
        let load = cx.background_spawn(async move {
            let shown = hunk.lines[run].to_vec();
            let unstaged = runtime
                .git_scoped_file_diff(&project_id, &resource, Some(GitDiffScope::Unstaged))
                .ok()
                .and_then(|diff| unstaged_change(&diff, line, &shown));
            let path = resource.relative_path.clone();
            let one_hunk = |lines| FileDiff {
                resource: resource.clone(),
                hunks: vec![DiffHunk {
                    header: String::new(),
                    lines,
                }],
                binary: false,
                truncated: false,
            };
            let mut prepared = PreparedDiff::build(&one_hunk(shown.clone()), false, usize::MAX);
            prepared
                .rows
                .retain(|row| matches!(row, PreparedDiffRow::Unified { .. }));
            ChangePeek {
                change,
                shown,
                rows: prepared.rows,
                max_chars: prepared.max_chars,
                syntax: DiffSyntax::of(&one_hunk(hunk.lines), &path, &theme),
                unstaged,
                asks_undo: false,
            }
        });
        self.peek_task = Some(cx.spawn_in(window, async move |this, cx| {
            let peek = load.await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.peek_task = None;
                view.peek = Some(peek);
                view.keep_peek_on_its_change(cx);
                if view.peek.is_some() {
                    view.peek_focus.focus(window, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Follows the open change when the file's diff is read again, and closes when it is gone.
    pub(super) fn keep_peek_on_its_change(&mut self, cx: &Context<Self>) {
        let Some(peek) = &mut self.peek else {
            return;
        };
        let diff = self.document.read(cx).last_diff.as_ref();
        let lines_of = |change: usize| {
            let marked = self.changes.get(change)?;
            let hunk = diff?.hunks.get(marked.hunk)?;
            hunk.lines.get(marked.lines.clone())
        };
        let same = |change: &usize| lines_of(*change) == Some(&peek.shown[..]);
        match Some(peek.change)
            .filter(same)
            .or_else(|| (0..self.changes.len()).find(same))
        {
            Some(change) => peek.change = change,
            None => self.peek = None,
        }
    }

    pub(super) fn is_changing_peek(&self) -> bool {
        self.peek_task.is_some() || self.change_action.is_some()
    }

    fn refuse_unsaved_edits(&self, cx: &mut Context<Self>) -> bool {
        let dirty = self.document.read(cx).dirty;
        if dirty {
            let words = "This file has unsaved edits. Save or discard them first.";
            toast(&self.state, words, true, cx);
        }
        dirty
    }

    pub(super) fn ask_to_undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.refuse_unsaved_edits(cx)
            && let Some(peek) = &mut self.peek
        {
            peek.asks_undo = true;
            self.peek_focus.focus(window, cx);
            cx.notify();
        }
    }

    pub(super) fn use_change(
        &mut self,
        action: BlockAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_changing_peek() || self.refuse_unsaved_edits(cx) {
            return;
        }
        let Some(lines) = self.peek.as_ref().and_then(|peek| peek.unstaged.clone()) else {
            return;
        };
        let document = self.document.read(cx);
        let (project_id, resource) = (document.project_id.clone(), document.resource.clone());
        let runtime = self.state.read(cx).runtime.clone();
        let work: Task<_> = cx.background_spawn(async move {
            runtime.git_change_block(&project_id, &resource, lines, action)
        });
        self.change_action = Some(cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.change_action = None;
                view.close_peek(window, cx);
                let path = &view.document.read(cx).resource.relative_path;
                let name = file_basename(path).to_owned();
                match (result, action) {
                    (Err(err), _) => {
                        toast(&view.state, format!("Git action failed: {err}"), true, cx);
                    }
                    (Ok(()), BlockAction::Undo) => {
                        toast(
                            &view.state,
                            format!("Undid one change in {name}"),
                            false,
                            cx,
                        );
                    }
                    (Ok(()), _) => {
                        toast(
                            &view.state,
                            format!("Staged one change in {name}"),
                            false,
                            cx,
                        );
                    }
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn cancel_undo(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let asked = self
            .peek
            .as_mut()
            .is_some_and(|peek| std::mem::take(&mut peek.asks_undo));
        if asked {
            self.peek_focus.focus(window, cx);
            cx.notify();
        }
        asked
    }
}
