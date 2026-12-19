//! Disk reload synchronization on repository changes and live editor preference application
//! for `CodeTabView`.

use gpui::{Context, Window};
use gpui_component::input::TabSize;
use sage_domain::editor::{EditorDocument, FileDiff};

use super::code_tab::CodeTabView;
use super::code_tab_bar::read_editor_prefs;

impl CodeTabView {
    pub(super) fn sync_pending_render_state(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.loading
            && let Some(line) = self.state.update(cx, |s, _| {
                s.editor_pending_line
                    .take_if(|(r, _)| r == &self.resource)
                    .map(|(_, l)| l)
            })
        {
            self.go_to_line(line, window, cx);
        }
        let settings_rev = self.state.read(cx).editor_settings_revision;
        if self.applied_settings_rev != settings_rev {
            let prefs = self.state.read(cx).editor_settings.clone();
            let (font, tab_size, spaces, wrap, nums, guides) = read_editor_prefs(&prefs);
            (self.applied_settings_rev, self.editor_font_size) = (settings_rev, font);
            let tab = TabSize {
                tab_size,
                hard_tabs: !spaces,
            };
            self.editor.update(cx, |ed, cx| {
                ed.set_line_number(nums, window, cx);
                ed.set_soft_wrap(wrap, window, cx);
                ed.set_indent_guides(guides, window, cx);
                ed.set_tab_size(tab, cx);
            });
        }
        self.sync_from_disk_on_git_change(cx);
    }

    /// Synchronizes a visible clean File tab against disk on repository changes (e.g. Git
    /// Discard, checkout, pull), sleeping hidden/Agent tabs and preserving edits and newer saves.
    fn sync_from_disk_on_git_change(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            self.disk_sync_task = None;
            return;
        }
        if self.loading || self.load_task.is_some() {
            return;
        }
        let st = self.state.read(cx);
        let (git_rev, save_rev, runtime) =
            (st.git_revision, st.editor_save_revision, st.runtime.clone());
        let active_matches = st
            .active_project
            .as_ref()
            .is_some_and(|p| p.id == self.project_id);
        let own_save = self.doc_revision != self.last_doc_rev
            && save_rev == self.last_save_rev.wrapping_add(1);
        (self.last_doc_rev, self.last_save_rev) = (self.doc_revision, save_rev);
        if self.last_git_rev == git_rev {
            return;
        }
        let self_save_echo = own_save && git_rev == self.last_git_rev.wrapping_add(1);
        self.last_git_rev = git_rev;
        if self_save_echo || !active_matches {
            return;
        }
        if !self.is_clean_for_disk_reload(cx) {
            self.refresh_git_gutter(cx);
            return;
        }
        let stamp = (
            self.edit_seq,
            self.doc_revision,
            self.doc_base.as_ref().map(|b| b.fingerprint.clone()),
            save_rev,
        );
        let (pid, resource) = (self.project_id.clone(), self.resource.clone());
        self.disk_sync_task = Some(cx.spawn(async move |this, cx| {
            let (doc, diff) = cx
                .background_executor()
                .spawn(async move {
                    let doc = runtime.open_editor_document(&pid, &resource).ok();
                    (doc, runtime.git_file_diff(&pid, &resource).ok())
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.disk_sync_task = None;
                v.apply_disk_sync_outcome(stamp, doc, diff, cx);
            });
        }));
    }

    fn is_clean_for_disk_reload(&self, cx: &Context<Self>) -> bool {
        !(self.dirty
            || self.loading
            || self.saving
            || self.load_task.is_some()
            || self.conflict_message.is_some()
            || self.load_error.is_some())
            && self.pending_editor_content.as_deref().map_or_else(
                || self.editor.read(cx).value().as_ref() == self.saved_content.as_str(),
                |pending| pending == self.saved_content,
            )
    }

    fn apply_disk_sync_outcome(
        &mut self,
        stamp: (u64, u64, Option<String>, u64),
        doc: Option<EditorDocument>,
        diff: Option<FileDiff>,
        cx: &mut Context<Self>,
    ) {
        if self.edit_seq != stamp.0
            || self.doc_revision != stamp.1
            || self.doc_base.as_ref().map(|b| b.fingerprint.as_str()) != stamp.2.as_deref()
            || self.state.read(cx).editor_save_revision != stamp.3
        {
            return;
        }
        self.last_diff = diff;
        if let Some(doc) = doc
            && !doc.dirty
            && doc.conflict.is_none()
            && self.is_clean_for_disk_reload(cx)
        {
            let changed = self.doc_base.as_ref().is_none_or(|b| {
                b.fingerprint != doc.base.fingerprint || b.byte_len != doc.base.byte_len
            }) || self.saved_content != doc.buffer.content
                || self.doc_line_ending != doc.line_ending;
            self.doc_base = Some(doc.base);
            if changed {
                (self.saved_content, self.doc_line_ending) =
                    (doc.buffer.content.clone(), doc.line_ending);
                (self.doc_revision, self.last_doc_rev) = (doc.buffer.revision, doc.buffer.revision);
                self.confirm_revert = false;
                self.pending_editor_content = Some(doc.buffer.content);
            }
        }
        self.apply_gutter_decorations(cx);
        cx.notify();
    }
}
