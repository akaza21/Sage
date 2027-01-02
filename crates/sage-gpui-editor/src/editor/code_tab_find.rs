use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{App, Context, Entity, Focusable as _, Subscription, Task, Window, prelude::*};
use gpui_component::input::{
    EditorState, InputEvent, InputState, RangeDecoration, RangeDecorationCollection,
    RangeDecorationStyle,
};
use gpui_component::{Rope, RopeExt as _};
use sage_core::error::AppError;
use sage_workspace::search::replace::{ReplaceSpec, Replacer};

use sage_gpui_core::state::WorkbenchState;

use super::code_tab::CodeTabView;
use super::code_tab_follow::keep_place_rope;
use super::rail_search_model::{find_in_rope, replace_all_in_rope};

pub(super) const MAX_FIND_MATCHES: usize = 5_000;
const TYPING_PAUSE: Duration = Duration::from_millis(120);
const QUERY_PAUSE_LARGE: Duration = Duration::from_millis(75);
const LARGE_FIND_BYTES: usize = 256 * 1024;

pub(super) struct FindWidget {
    pub(super) state: Entity<WorkbenchState>,
    editor: Entity<EditorState>,
    pub(super) query: Entity<InputState>,
    pub(super) replacement: Entity<InputState>,
    open: bool,
    pub(super) replace_open: bool,
    pub(super) modes: [bool; 3],
    pub(super) matches: Vec<Range<usize>>,
    pub(super) current: usize,
    pub(super) error: Option<String>,
    marks: RangeDecorationCollection,
    active_mark: RangeDecorationCollection,
    content_revision: u64,
    search_cancel: Arc<AtomicBool>,
    pending_step: Option<bool>,
    task: Option<Task<()>>,
    _subs: [Subscription; 4],
}

impl FindWidget {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        editor: Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Find"));
        let replacement = cx.new(|cx| InputState::new(window, cx).placeholder("Replace"));
        let (marks, active_mark) = editor.update(cx, |editor, cx| {
            (
                editor.create_range_decorations_collection(Vec::new(), cx),
                editor.create_range_decorations_collection(Vec::new(), cx),
            )
        });
        let subs = [
            cx.subscribe(&editor, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.text_changed(cx);
                }
            }),
            cx.observe(&editor, |this, ed, cx| {
                if !ed.read(cx).is_editable() && std::mem::take(&mut this.replace_open) {
                    cx.notify();
                }
            }),
            cx.subscribe(&query, |this, _, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    let delay = if this.editor.read(cx).text().len() > LARGE_FIND_BYTES {
                        QUERY_PAUSE_LARGE
                    } else {
                        Duration::ZERO
                    };
                    this.search(delay, true, cx);
                }
                InputEvent::PressEnter { shift, .. } => this.step(!shift, cx),
                _ => {}
            }),
            cx.subscribe_in(
                &replacement,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) && this.can_edit(cx) {
                        this.replace_current(window, cx);
                    }
                },
            ),
        ];
        Self {
            state,
            editor,
            query,
            replacement,
            open: false,
            replace_open: false,
            modes: [false; 3],
            matches: Vec::new(),
            current: 0,
            error: None,
            marks,
            active_mark,
            content_revision: 0,
            search_cancel: Arc::new(AtomicBool::new(false)),
            pending_step: None,
            task: None,
            _subs: subs,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn can_edit(&self, cx: &App) -> bool {
        self.editor.read(cx).is_editable()
    }

    pub(super) fn open(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let from_editor = !self.open || self.editor.focus_handle(cx).is_focused(window);
        self.open = true;
        self.replace_open = (self.replace_open || replace) && self.can_edit(cx);
        let selected = self.editor.read(cx).selected_text().to_string();
        self.query.update(cx, |query, cx| {
            if from_editor && !selected.is_empty() && !selected.contains('\n') {
                query.set_value(selected, window, cx);
            }
            query.focus(window, cx);
            query.select_all(window, cx);
        });
        self.search(Duration::ZERO, false, cx);
        cx.notify();
    }

    pub(super) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.search_cancel.store(true, Ordering::Relaxed);
        self.task = None;
        self.pending_step = None;
        self.matches.clear();
        self.clear_marks(cx);
        self.editor
            .update(cx, |editor, cx| editor.focus(window, cx));
        cx.notify();
    }

    fn clear_marks(&self, cx: &mut Context<Self>) {
        self.marks.set(Vec::new(), cx);
        self.active_mark.set(Vec::new(), cx);
    }

    pub(super) fn text_changed(&mut self, cx: &mut Context<Self>) {
        self.content_revision = self.content_revision.wrapping_add(1);
        if self.open && self.task.is_none() {
            self.search(TYPING_PAUSE, false, cx);
        }
    }

    pub(super) fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.task.is_some() {
            self.pending_step = Some(forward);
            return;
        }
        let Some(last) = self.matches.len().checked_sub(1) else {
            return;
        };
        let selected = self.editor.read(cx).selected_range();
        self.current = if forward {
            let next = self.matches.partition_point(|m| m.start < selected.end);
            if next > last { 0 } else { next }
        } else {
            self.matches
                .partition_point(|m| m.end <= selected.start)
                .checked_sub(1)
                .unwrap_or(last)
        };
        self.select_current(false, cx);
    }

    pub(super) fn replace_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_edit(cx) {
            return;
        }
        if self.task.is_some() {
            return self.search(Duration::ZERO, true, cx);
        }
        let Some(found) = self.matches.get(self.current).cloned() else {
            return;
        };
        if self.editor.read(cx).selected_range() != found {
            return self.select_current(false, cx);
        }
        let (line_text, rel_range) = {
            let rope = self.editor.read(cx).text();
            let row = rope.offset_to_point(found.start).row;
            let start = rope.line_start_offset(row);
            let line = rope.slice_line(row).to_string();
            let line = line.strip_suffix('\r').unwrap_or(&line).to_owned();
            (line, (found.start - start)..(found.end - start))
        };
        match Replacer::keeping_spaces(&self.spec(cx))
            .and_then(|r| r.replacement_at(&line_text, &rel_range))
        {
            Ok(text) => {
                self.editor.update(cx, |ed, cx| {
                    ed.set_selected_range(found, cx);
                    ed.replace(text, window, cx);
                });
                self.search(Duration::ZERO, true, cx);
            }
            Err(error) => {
                self.error = Some(plain_error(error));
                cx.notify();
            }
        }
    }

    pub(super) fn can_replace_all(&self, cx: &App) -> bool {
        self.open
            && self.replace_open
            && self.can_edit(cx)
            && !self.query.read(cx).value().is_empty()
    }

    pub(super) fn replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_replace_all(cx) {
            return;
        }
        self.search_cancel.store(true, Ordering::Relaxed);
        let spec = self.spec(cx);
        let (text, before_rev, before_len) = {
            let rope = self.editor.read(cx).text();
            (rope.clone(), self.content_revision, rope.len())
        };
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let replaced = cx
                .background_spawn(async move { replace_all_in_rope(&text, &spec) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.task = None;
                if !this.can_edit(cx) {
                    return;
                }
                match replaced {
                    Ok(replaced) if replaced.count > 0 => {
                        this.clear_marks(cx);
                        this.editor.update(cx, |editor, cx| {
                            if editor.is_editable()
                                && (this.content_revision, editor.text().len())
                                    == (before_rev, before_len)
                            {
                                let next = Rope::from(replaced.content.as_str());
                                keep_place_rope(editor, &next, cx, |editor, _, cx| {
                                    editor.replace_all(replaced.content, window, cx);
                                });
                            }
                        });
                        this.search(Duration::ZERO, false, cx);
                    }
                    Ok(_) => this.search(Duration::ZERO, false, cx),
                    Err(error) => {
                        this.error = Some(plain_error(error));
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn spec(&self, cx: &App) -> ReplaceSpec {
        let [case_sensitive, whole_word, use_regex] = self.modes;
        ReplaceSpec {
            query: self.query.read(cx).value().to_string(),
            replacement: self.replacement.read(cx).value().to_string(),
            case_sensitive,
            whole_word,
            use_regex,
            preserve_case: false,
        }
    }

    fn search(&mut self, delay: Duration, select: bool, cx: &mut Context<Self>) {
        self.search_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.search_cancel = cancel.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let Ok((text, searched_rev, searched_len, spec)) = this.read_with(cx, |this, cx| {
                let spec = ReplaceSpec {
                    replacement: String::new(),
                    ..this.spec(cx)
                };
                let rope = this.editor.read(cx).text();
                (rope.clone(), this.content_revision, rope.len(), spec)
            }) else {
                return;
            };
            let task_cancel = cancel.clone();
            let found = cx
                .background_spawn(async move {
                    find_in_rope(&text, &spec, MAX_FIND_MATCHES, &task_cancel)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !Arc::ptr_eq(&this.search_cancel, &cancel) {
                    return;
                }
                this.task = None;
                if !this.open {
                    return;
                }
                if (this.content_revision, this.editor.read(cx).text().len())
                    != (searched_rev, searched_len)
                {
                    this.search(TYPING_PAUSE, select, cx);
                    return;
                }
                let matches = match found {
                    Ok(Some(matches)) => matches,
                    Ok(None) => return,
                    Err(error) => {
                        this.matches.clear();
                        this.error = Some(plain_error(error));
                        this.clear_marks(cx);
                        cx.notify();
                        return;
                    }
                };
                this.matches = matches;
                this.error = None;
                let caret = this.editor.read(cx).selected_range().start;
                let next = this.matches.partition_point(|m| m.start < caret);
                this.current = if next < this.matches.len() { next } else { 0 };
                if select {
                    this.select_current(true, cx);
                } else {
                    this.mark_matches(true, cx);
                }
                if let Some(forward) = this.pending_step.take() {
                    this.step(forward, cx);
                }
            });
        }));
    }

    pub(super) fn toggle_replace(&mut self, cx: &mut Context<Self>) {
        self.replace_open = self.can_edit(cx) && !self.replace_open;
        cx.notify();
    }

    pub(super) fn toggle_mode(&mut self, mode: usize, cx: &mut Context<Self>) {
        self.modes[mode] = !self.modes[mode];
        self.search(Duration::ZERO, true, cx);
        cx.notify();
    }

    fn select_current(&mut self, rebuild_all: bool, cx: &mut Context<Self>) {
        if let Some(found) = self.matches.get(self.current).cloned() {
            self.editor
                .update(cx, |editor, cx| editor.set_selected_range(found, cx));
        }
        self.mark_matches(rebuild_all, cx);
    }

    fn mark_matches(&self, rebuild_all: bool, cx: &mut Context<Self>) {
        let color = self.state.read(cx).palette().warning;
        let fill = |r: Range<usize>, alpha| {
            RangeDecoration::new(r)
                .with_style(RangeDecorationStyle::Fill)
                .with_color(color.opacity(alpha))
        };
        if rebuild_all {
            let decs = self.matches.iter().cloned().map(|r| fill(r, 0.28));
            self.marks.set(decs.collect(), cx);
        }
        let active = self
            .matches
            .get(self.current)
            .cloned()
            .map(|r| fill(r, 0.45));
        self.active_mark.set(active.into_iter().collect(), cx);
        cx.notify();
    }
}

impl CodeTabView {
    pub(super) fn open_find(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let ro = self.is_read_only(cx);
        self.match_decorations.set(Vec::new(), cx);
        self.find
            .update(cx, |find, cx| find.open(replace && !ro, window, cx));
    }

    pub(super) fn toggle_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.read(cx).is_open() {
            self.find.update(cx, |find, cx| find.close(window, cx));
        } else {
            self.open_find(false, window, cx);
        }
    }

    pub(super) fn step_find(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.read(cx).is_open() {
            self.find.update(cx, |find, cx| find.step(forward, cx));
        } else {
            self.open_find(false, window, cx);
        }
    }
}

pub(super) fn plain_error(error: AppError) -> String {
    match error {
        AppError::InvalidRequest(reason) | AppError::ResourceLimit(reason) => reason,
        error => error.to_string(),
    }
}
