//! Disk reload synchronization on repository changes (`#1402`) and shared save completion
//! for `CodeDocument`.

use std::io::ErrorKind;
use std::time::Duration;

use gpui::{Context, SharedString};
use sage_core::error::AppError;
use sage_domain::editor::DocumentVersion;

use sage_gpui_core::runtime::EditorConditionalOpen;

use super::code_document::{CodeDocument, DocumentEvent, SaveReason};
use super::code_options::{DiskSyncOutcome, inspect_and_chunk_display, rope_eq_str};
use super::code_tab_bar::file_basename;

const READ_AGAIN_AFTER: Duration = Duration::from_secs(5);

fn not_text(err: &AppError) -> Option<String> {
    matches!(
        err,
        AppError::InvalidRequest(_) | AppError::ResourceLimit(_)
    )
    .then(|| err.public_message())
}

fn could_not_read(err: &AppError) -> bool {
    match err {
        AppError::ComputerDidNotAnswer(_) => true,
        AppError::Io(error) => error.kind() != ErrorKind::NotFound,
        _ => false,
    }
}

impl CodeDocument {
    #[expect(
        clippy::too_many_arguments,
        reason = "shared save completion for both full responses and compact receipts"
    )]
    pub(super) fn finish_applied_save(
        &mut self,
        saved_text: SharedString,
        base: DocumentVersion,
        line_ending: String,
        buffer_revision: u64,
        saved_edit_seq: u64,
        is_typed_since: bool,
        reason: SaveReason,
        cx: &mut Context<Self>,
    ) {
        self.is_deleted = false;
        self.unreadable = None;
        self.last_disk_stat = None;
        self.saved_content = saved_text;
        self.doc_base = Some(base);
        self.saved_line_ending.clone_from(&line_ending);
        if saved_edit_seq == self.edit_seq && line_ending != "none" {
            self.doc_line_ending = line_ending;
        }
        let still_dirty = is_typed_since || self.has_other_line_ending();
        self.doc_revision = buffer_revision;
        self.last_doc_rev = self.doc_revision ^ 1;
        self.conflict = None;
        self.confirm_revert = false;
        self.auto_save_failed = false;
        self.copy.told_failure = None;
        self.dirty = still_dirty;
        self.sync_tab_dirty(still_dirty, cx);
        let name = file_basename(&self.resource.relative_path).to_owned();
        let tab_id = self.tab_id.clone();
        let should_close = reason == SaveReason::Closing && !still_dirty;
        let failures = std::mem::take(&mut self.failure_messages);
        self.state.update(cx, |st, cx| {
            for failure in failures {
                st.forget_message(failure, cx);
            }
            st.editor_save_revision = st.editor_save_revision.wrapping_add(1);
            if reason != SaveReason::Auto {
                st.push_toast(format!("Saved {name}"), false);
            }
            if should_close {
                st.remember_closed_tab(&tab_id);
                st.close_editor_tab(&tab_id, cx);
            } else {
                cx.notify();
            }
        });
        if !should_close {
            self.refresh_git_gutter(cx);
            self.auto_save_soon(cx);
        }
    }

    /// Synchronizes a visible clean File tab against disk on repository changes (e.g. Git
    /// Discard, checkout, pull), using conditional remote opens (`#1402`) to transfer 0 body
    /// bytes when disk content is unchanged.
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
        let file_in_repo_changes = st
            .repositories
            .roots
            .iter()
            .flat_map(|root| &root.changes)
            .any(|change| change.resource == self.resource);
        let own_save = self.doc_revision != self.last_doc_rev && save_rev != self.last_save_rev;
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
        if !self.disk_stale || !active || self.resource.is_untitled() {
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
        let known_base = self.doc_base.clone();
        let fp = known_base.as_ref().map(|b| b.fingerprint.clone());
        let prev_stat = self.last_disk_stat;
        let had_gutter_diff = self
            .last_diff
            .as_ref()
            .is_some_and(|diff| !diff.hunks.is_empty());
        let needs_gutter_diff = had_gutter_diff || file_in_repo_changes;
        let stamp = (self.edit_seq, self.doc_revision, fp);
        self.disk_sync_task = Some(self.file_work(
            move |runtime, project_id, file| {
                let mut fast_unchanged = false;
                let mut unchanged_base = None;
                let mut stat = prev_stat;
                let mut document = None;
                let mut large_file = None;
                let mut display_override = None;
                let mut is_deleted = false;
                let mut unreadable = None;
                let mut was_not_read = false;

                match runtime.open_editor_document_if_changed(
                    &project_id,
                    &file,
                    prev_stat,
                    known_base.as_ref(),
                ) {
                    Ok(EditorConditionalOpen::Unchanged {
                        base,
                        stat: next_stat,
                        ..
                    }) => {
                        fast_unchanged = true;
                        unchanged_base = Some(base);
                        stat = next_stat.or(prev_stat);
                    }
                    Ok(EditorConditionalOpen::Deleted { .. }) => {
                        is_deleted = true;
                        stat = None;
                    }
                    Ok(EditorConditionalOpen::Changed {
                        document: doc,
                        stat: next_stat,
                    }) => {
                        let (lf, disp) = inspect_and_chunk_display(&doc.buffer.content);
                        large_file = Some(lf);
                        display_override = disp;
                        document = Some(*doc);
                        stat = next_stat;
                    }
                    Err(err) => {
                        unreadable = not_text(&err);
                        was_not_read = could_not_read(&err);
                        let root = runtime.project_root_path(&project_id, &file.root_id);
                        is_deleted = root.is_some_and(|root| {
                            root.is_dir() && !root.join(&file.relative_path).exists()
                        });
                    }
                }
                let diff = if needs_gutter_diff || !fast_unchanged {
                    Some(runtime.git_file_diff(&project_id, &file).ok())
                } else {
                    None
                };
                DiskSyncOutcome {
                    fast_unchanged,
                    unchanged_base,
                    stat,
                    document,
                    large_file,
                    display_override,
                    is_deleted,
                    unreadable,
                    was_not_read: was_not_read && !is_deleted,
                    diff,
                }
            },
            move |view, outcome, cx| {
                view.disk_sync_task = None;
                view.apply_disk_sync_outcome(stamp, outcome, cx);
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
                document.was_not_read = on_disk.as_ref().is_err_and(could_not_read);
                document.read_again_soon(cx);
                if let Err(err) = &on_disk
                    && let Some(reason) = not_text(err)
                {
                    document.unreadable = Some(reason);
                    document.is_deleted = false;
                    document.conflict = None;
                }
                let (Ok(on_disk), Some(base)) = (on_disk, &document.doc_base) else {
                    return;
                };
                document.unreadable = None;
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

    pub(super) fn read_again(&mut self, cx: &mut Context<Self>) {
        self.disk_stale = true;
        self.disk_sync_task = None;
        cx.notify();
    }

    fn read_again_soon(&mut self, cx: &mut Context<Self>) {
        self.disk_sync_task = self.was_not_read.then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(READ_AGAIN_AFTER).await;
                let _ = this.update(cx, |document, cx| document.read_again(cx));
            })
        });
    }

    fn is_clean_for_disk_reload(&self) -> bool {
        let blocked = self.dirty
            || self.loading
            || self.saving
            || self.load_task.is_some()
            || self.conflict.is_some()
            || self.load_error.is_some();
        !blocked && rope_eq_str(&self.text, &self.saved_content)
    }

    fn apply_disk_sync_outcome(
        &mut self,
        stamp: (u64, u64, Option<String>),
        outcome: DiskSyncOutcome,
        cx: &mut Context<Self>,
    ) {
        let fp = self.doc_base.as_ref().map(|b| b.fingerprint.as_str());
        if (self.edit_seq, self.doc_revision, fp) != (stamp.0, stamp.1, stamp.2.as_deref()) {
            return;
        }
        if let Some(diff) = outcome.diff {
            self.last_diff = diff;
        }
        self.is_deleted = outcome.is_deleted;
        self.was_not_read = outcome.was_not_read;
        self.read_again_soon(cx);
        if !outcome.fast_unchanged && !outcome.was_not_read {
            self.unreadable = outcome.unreadable;
        }
        if self.is_clean_for_disk_reload() {
            self.disk_stale = false;
            let was_read = self.unreadable.is_none() && !self.was_not_read;
            self.last_disk_stat = outcome.stat.filter(|_| was_read);
            if outcome.fast_unchanged {
                if let Some(base) = outcome.unchanged_base {
                    self.doc_base = Some(base);
                }
                cx.emit(DocumentEvent::GutterChanged);
                cx.notify();
                return;
            }
            if let Some(doc) = outcome
                .document
                .filter(|d| !d.dirty && d.conflict.is_none())
            {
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
                    self.base_edits.reset();
                    if let Some(large_file) = outcome.large_file {
                        self.take_size(large_file, outcome.display_override);
                    }
                    self.replace_text(content, cx);
                }
            }
        }
        cx.emit(DocumentEvent::GutterChanged);
        cx.notify();
    }
}
