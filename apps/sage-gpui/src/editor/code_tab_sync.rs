//! Disk reload synchronization on repository changes and live editor preference application
//! for `CodeTabView`.

use gpui::{Context, Window};
use gpui_component::input::TabSize;
use sage_domain::editor::{EditorDocument, FileDiff};

use super::code_tab::CodeTabView;
use super::code_tab_bar::read_editor_prefs;

impl CodeTabView {
    pub(super) fn apply_editor_settings_if_needed(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settings_rev = self.state.read(cx).editor_settings_revision;
        if self.applied_settings_rev == settings_rev {
            return;
        }
        let prefs = self.state.read(cx).editor_settings.clone();
        let (font_size, tab_size, insert_spaces, word_wrap, line_numbers, indent_guides) =
            read_editor_prefs(&prefs);
        self.applied_settings_rev = settings_rev;
        self.editor_font_size = font_size;
        self.editor.update(cx, |ed, cx| {
            ed.set_line_number(line_numbers, window, cx);
            ed.set_soft_wrap(word_wrap, window, cx);
            ed.set_indent_guides(indent_guides, window, cx);
            ed.set_tab_size(
                TabSize {
                    tab_size,
                    hard_tabs: !insert_spaces,
                },
                cx,
            );
        });
    }

    /// Synchronizes a clean open File tab against disk when repository state changes
    /// (e.g. Git Discard, checkout, pull), while preserving unsaved edits on dirty tabs.
    pub(super) fn sync_from_disk_on_git_change(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.saving || self.load_task.is_some() {
            return;
        }
        let (git_rev, active_matches, runtime) = {
            let st = self.state.read(cx);
            let matches = st
                .active_project
                .as_ref()
                .is_some_and(|p| p.id == self.project_id);
            (st.git_revision, matches, st.runtime.clone())
        };
        if self.last_git_rev == git_rev {
            return;
        }
        self.last_git_rev = git_rev;
        if !active_matches {
            return;
        }
        if !self.is_clean_for_disk_reload(cx) {
            self.refresh_git_gutter(cx);
            return;
        }
        let pid = self.project_id.clone();
        let resource = self.resource.clone();
        self.disk_sync_task = Some(cx.spawn(async move |this, cx| {
            let outcome: (Option<EditorDocument>, Option<FileDiff>) = cx
                .background_executor()
                .spawn(async move {
                    let doc = runtime.open_editor_document(&pid, &resource).ok();
                    let diff = runtime.git_file_diff(&pid, &resource).ok();
                    (doc, diff)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.disk_sync_task = None;
                view.apply_disk_sync_outcome(outcome.0, outcome.1, cx);
            });
        }));
    }

    fn is_clean_for_disk_reload(&self, cx: &Context<Self>) -> bool {
        if self.dirty
            || self.loading
            || self.saving
            || self.load_task.is_some()
            || self.conflict_message.is_some()
            || self.load_error.is_some()
        {
            return false;
        }
        match &self.pending_editor_content {
            Some(pending) => pending == &self.saved_content,
            None => self.editor.read(cx).value().as_ref() == self.saved_content.as_str(),
        }
    }

    fn apply_disk_sync_outcome(
        &mut self,
        doc: Option<EditorDocument>,
        diff: Option<FileDiff>,
        cx: &mut Context<Self>,
    ) {
        self.last_diff = diff;
        if let Some(doc) = doc
            && !doc.dirty
            && doc.conflict.is_none()
            && self.is_clean_for_disk_reload(cx)
        {
            let disk_changed = self.doc_base.as_ref().is_none_or(|b| {
                b.fingerprint != doc.base.fingerprint || b.byte_len != doc.base.byte_len
            }) || self.saved_content != doc.buffer.content
                || self.doc_line_ending != doc.line_ending;
            self.doc_base = Some(doc.base);
            if disk_changed {
                self.saved_content = doc.buffer.content.clone();
                self.doc_line_ending = doc.line_ending;
                self.doc_revision = doc.buffer.revision;
                self.confirm_revert = false;
                self.pending_editor_content = Some(doc.buffer.content);
            }
        }
        self.apply_gutter_decorations(cx);
        cx.notify();
    }
}
