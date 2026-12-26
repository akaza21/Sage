//! Disk reload synchronization on repository changes for `CodeDocument`.

use gpui::{Context, SharedString};
use sage_domain::editor::{EditorDocument, FileDiff};

use super::code_document::{CodeDocument, DocumentEvent};

impl CodeDocument {
    /// Synchronizes a visible clean File tab against disk on repository changes (e.g. Git
    /// Discard, checkout, pull), sleeping hidden/Agent tabs and retrying when edits revert clean.
    pub(super) fn sync_from_disk_on_git_change(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            self.disk_sync_task = None;
            return;
        }
        if self.loading || self.load_task.is_some() {
            return;
        }
        let st = self.state.read(cx);
        let (git_rev, save_rev) = (st.git_revision, st.editor_save_revision);
        let active = st
            .active_project
            .as_ref()
            .is_some_and(|p| p.id == self.project_id);
        let is_opened_again = st.is_tab_opened_again(&self.tab_id);
        let own_save = self.doc_revision != self.last_doc_rev
            && save_rev == self.last_save_rev.wrapping_add(1);
        (self.last_doc_rev, self.last_save_rev) = (self.doc_revision, save_rev);
        let git_changed = self.last_git_rev != git_rev;
        let self_save_echo = own_save && git_rev == self.last_git_rev.wrapping_add(1);
        self.last_git_rev = git_rev;
        if own_save && (!git_changed || self_save_echo) {
            self.disk_stale = false;
        } else if git_changed && active {
            self.disk_stale = true;
        }
        if self.load_error.is_some() && (self.disk_stale && active || is_opened_again) {
            self.disk_stale = false;
            self.state
                .update(cx, |state, _| state.forget_tab_opened_again());
            self.spawn_load_document(cx);
            self.refresh_git_gutter(cx);
            return;
        }
        if !self.disk_stale || !active {
            return;
        }
        let is_clean = self.is_clean_for_disk_reload();
        if !is_clean && git_changed {
            self.refresh_git_gutter(cx);
        }
        if !git_changed && self.disk_sync_task.is_some() {
            return;
        }
        if !is_clean {
            return self.compare_unsaved_text_with_disk(cx);
        }
        let fp = self.doc_base.as_ref().map(|b| b.fingerprint.clone());
        let stamp = (self.edit_seq, self.doc_revision, fp);
        self.disk_sync_task = Some(self.file_work(
            |runtime, project_id, file| {
                let document = runtime.open_editor_document(&project_id, &file).ok();
                let root = runtime.project_root_path(&project_id, &file.root_id);
                let is_deleted = document.is_none()
                    && root.is_some_and(|root| {
                        root.is_dir() && !root.join(&file.relative_path).exists()
                    });
                let diff = runtime.git_file_diff(&project_id, &file).ok();
                (document, is_deleted, diff)
            },
            move |view, (document, is_deleted, diff), cx| {
                view.disk_sync_task = None;
                view.apply_disk_sync_outcome(stamp, document, diff, cx);
                view.is_deleted = is_deleted;
            },
            cx,
        ));
    }

    fn compare_unsaved_text_with_disk(&mut self, cx: &mut Context<Self>) {
        self.disk_sync_task = Some(self.file_work(
            |runtime, project_id, file| runtime.editor_file_on_disk(&project_id, &file),
            |document, on_disk, cx| {
                document.disk_sync_task = None;
                if document.saving || document.load_task.is_some() {
                    return;
                }
                document.disk_stale = false;
                let (Ok(on_disk), Some(base)) = (on_disk, &document.doc_base) else {
                    return;
                };
                if base.fingerprint != on_disk.fingerprint {
                    document.is_deleted = document.show_conflict(on_disk);
                } else {
                    document.is_deleted = false;
                    if document.conflict.take().is_some() {
                        document.note_change(cx);
                    }
                }
            },
            cx,
        ));
    }

    fn is_clean_for_disk_reload(&self) -> bool {
        let blocked = self.dirty
            || self.loading
            || self.saving
            || self.load_task.is_some()
            || self.conflict.is_some()
            || self.load_error.is_some();
        !blocked && self.text == self.saved_content
    }

    fn apply_disk_sync_outcome(
        &mut self,
        stamp: (u64, u64, Option<String>),
        doc: Option<EditorDocument>,
        diff: Option<FileDiff>,
        cx: &mut Context<Self>,
    ) {
        let fp = self.doc_base.as_ref().map(|b| b.fingerprint.as_str());
        if (self.edit_seq, self.doc_revision, fp) != (stamp.0, stamp.1, stamp.2.as_deref()) {
            return;
        }
        self.last_diff = diff;
        if self.is_clean_for_disk_reload() {
            self.disk_stale = false;
            if let Some(doc) = doc.filter(|d| !d.dirty && d.conflict.is_none()) {
                let base_eq = self.doc_base.as_ref().is_some_and(|b| {
                    b.fingerprint == doc.base.fingerprint && b.byte_len == doc.base.byte_len
                });
                let content = SharedString::from(doc.buffer.content);
                let changed = !base_eq
                    || self.saved_content != content
                    || (doc.line_ending != "none" && self.doc_line_ending != doc.line_ending);
                self.doc_base = Some(doc.base);
                if changed {
                    self.saved_content = content.clone();
                    self.saved_line_ending.clone_from(&doc.line_ending);
                    self.encoding = doc.encoding;
                    if doc.line_ending != "none" {
                        self.doc_line_ending = doc.line_ending;
                    }
                    self.doc_revision = doc.buffer.revision;
                    self.last_doc_rev = doc.buffer.revision;
                    self.confirm_revert = false;
                    self.replace_text(content, cx);
                }
            }
        }
        cx.emit(DocumentEvent::GutterChanged);
        cx.notify();
    }
}
