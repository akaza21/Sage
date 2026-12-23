use std::ops::Range;
use std::time::Duration;

use gpui::{App, Context, Entity, Focusable as _, Subscription, Task, Window, prelude::*};
use gpui_component::input::{
    EditorState, InputEvent, InputState, RangeDecoration, RangeDecorationCollection,
    RangeDecorationStyle,
};
use sage_core::error::AppError;
use sage_workspace::MAX_EDITABLE_BYTES;
use sage_workspace::search::replace::{ReplaceSpec, Replacer};

use crate::state::WorkbenchState;

use super::code_tab::CodeTabView;
use super::code_tab_keys::{FindInFile, FindNext, FindPrevious, ReplaceAllInFile, ReplaceInFile};

pub(super) const MAX_FIND_MATCHES: usize = 5_000;
const TYPING_PAUSE: Duration = Duration::from_millis(120);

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
    pending_step: Option<bool>,
    task: Option<Task<()>>,
    _subs: [Subscription; 3],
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
        let marks = editor.update(cx, |editor, cx| {
            editor.create_range_decorations_collection(Vec::new(), cx)
        });
        let subs = [
            cx.subscribe(&editor, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.text_changed(cx);
                }
            }),
            cx.subscribe(&query, |this, _, event: &InputEvent, cx| match event {
                InputEvent::Change => this.search(Duration::ZERO, true, cx),
                InputEvent::PressEnter { shift, .. } => this.step(!shift, cx),
                _ => {}
            }),
            cx.subscribe_in(
                &replacement,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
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
            pending_step: None,
            task: None,
            _subs: subs,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn open(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let from_editor = !self.open || self.editor.focus_handle(cx).is_focused(window);
        self.open = true;
        self.replace_open |= replace;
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
        self.task = None;
        self.pending_step = None;
        self.matches.clear();
        self.marks.set(Vec::new(), cx);
        self.editor
            .update(cx, |editor, cx| editor.focus(window, cx));
        cx.notify();
    }

    pub(super) fn text_changed(&mut self, cx: &mut Context<Self>) {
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
            let before = self.matches.partition_point(|m| m.end <= selected.start);
            before.checked_sub(1).unwrap_or(last)
        };
        self.select_current(cx);
    }

    pub(super) fn replace_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() {
            self.search(Duration::ZERO, true, cx);
            return;
        }
        let Some(found) = self.matches.get(self.current).cloned() else {
            return;
        };
        if self.editor.read(cx).selected_range() != found {
            self.select_current(cx);
            return;
        }
        let content = self.editor.read(cx).value();
        let replaced = Replacer::keeping_spaces(&self.spec(cx))
            .and_then(|replacer| replacer.replacement_at(&content, &found));
        match replaced {
            Ok(text) => {
                self.editor.update(cx, |editor, cx| {
                    editor.set_selected_range(found, cx);
                    editor.replace(text, window, cx);
                });
                self.search(Duration::ZERO, true, cx);
            }
            Err(error) => self.show_error(plain_error(error), cx),
        }
    }

    pub(super) fn can_replace_all(&self, cx: &App) -> bool {
        self.open && self.replace_open && !self.query.read(cx).value().is_empty()
    }

    pub(super) fn replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_replace_all(cx) {
            return;
        }
        let spec = self.spec(cx);
        let text = self.editor.read(cx).text().clone();
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let before = text.clone();
            let replaced = cx
                .background_spawn(async move {
                    Replacer::keeping_spaces(&spec)?.replace(
                        &before.to_string(),
                        None,
                        0,
                        MAX_EDITABLE_BYTES as usize,
                    )
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.task = None;
                match replaced {
                    Ok(replaced) if replaced.count > 0 => {
                        this.marks.set(Vec::new(), cx);
                        this.editor.update(cx, |editor, cx| {
                            if *editor.text() == text {
                                let scroll = editor.scroll_offset();
                                editor.replace_all(replaced.content, window, cx);
                                editor.set_scroll_offset(scroll, cx);
                            }
                        });
                        this.search(Duration::ZERO, false, cx);
                    }
                    Ok(_) => this.search(Duration::ZERO, false, cx),
                    Err(error) => this.show_error(plain_error(error), cx),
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
        self.task = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let Ok((text, spec)) = this.read_with(cx, |this, cx| {
                let spec = ReplaceSpec {
                    replacement: String::new(),
                    ..this.spec(cx)
                };
                (this.editor.read(cx).text().clone(), spec)
            }) else {
                return;
            };
            let searched = text.clone();
            let found = cx
                .background_spawn(async move {
                    if spec.query.is_empty() {
                        return Ok(Vec::new());
                    }
                    Replacer::keeping_spaces(&spec)
                        .map(|replacer| replacer.matches(&text.to_string(), MAX_FIND_MATCHES))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                if !this.open {
                    return;
                }
                if *this.editor.read(cx).text() != searched {
                    this.search(TYPING_PAUSE, select, cx);
                    return;
                }
                (this.matches, this.error) = match found {
                    Ok(matches) => (matches, None),
                    Err(error) => (Vec::new(), Some(plain_error(error))),
                };
                let caret = this.editor.read(cx).selected_range().start;
                let next = this.matches.partition_point(|m| m.start < caret);
                this.current = if next < this.matches.len() { next } else { 0 };
                if select {
                    this.select_current(cx);
                } else {
                    this.mark_matches(cx);
                }
                if let Some(forward) = this.pending_step.take() {
                    this.step(forward, cx);
                }
            });
        }));
    }

    pub(super) fn toggle_replace(&mut self, cx: &mut Context<Self>) {
        self.replace_open = !self.replace_open;
        cx.notify();
    }

    pub(super) fn toggle_mode(&mut self, mode: usize, cx: &mut Context<Self>) {
        self.modes[mode] = !self.modes[mode];
        self.search(Duration::ZERO, true, cx);
        cx.notify();
    }

    fn show_error(&mut self, error: String, cx: &mut Context<Self>) {
        self.error = Some(error);
        cx.notify();
    }

    fn select_current(&mut self, cx: &mut Context<Self>) {
        if let Some(found) = self.matches.get(self.current).cloned() {
            self.editor
                .update(cx, |editor, cx| editor.set_selected_range(found, cx));
        }
        self.mark_matches(cx);
    }

    fn mark_matches(&self, cx: &mut Context<Self>) {
        let color = self.state.read(cx).palette().warning;
        let marks = self.matches.iter().enumerate().map(|(index, found)| {
            let strength = if index == self.current { 0.6 } else { 0.28 };
            RangeDecoration::new(found.clone())
                .with_style(RangeDecorationStyle::Fill)
                .with_color(color.opacity(strength))
        });
        self.marks.set(marks.collect(), cx);
        cx.notify();
    }
}

impl CodeTabView {
    pub(super) fn on_find_in_file(
        &mut self,
        _: &FindInFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_find(false, window, cx);
    }

    pub(super) fn on_replace_in_file(
        &mut self,
        _: &ReplaceInFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_find(true, window, cx);
    }

    pub(super) fn on_find_next(
        &mut self,
        _: &FindNext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_find(true, window, cx);
    }

    pub(super) fn on_find_previous(
        &mut self,
        _: &FindPrevious,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step_find(false, window, cx);
    }

    pub(super) fn on_replace_all(
        &mut self,
        _: &ReplaceAllInFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.find
            .update(cx, |find, cx| find.replace_all(window, cx));
    }

    fn open_find(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.match_decorations.set(Vec::new(), cx);
        self.find
            .update(cx, |find, cx| find.open(replace, window, cx));
    }

    pub(super) fn toggle_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.read(cx).is_open() {
            self.find.update(cx, |find, cx| find.close(window, cx));
        } else {
            self.open_find(false, window, cx);
        }
    }

    fn step_find(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.read(cx).is_open() {
            self.find.update(cx, |find, cx| find.step(forward, cx));
        } else {
            self.open_find(false, window, cx);
        }
    }
}

fn plain_error(error: AppError) -> String {
    match error {
        AppError::InvalidRequest(reason) | AppError::ResourceLimit(reason) => reason,
        error => error.to_string(),
    }
}
