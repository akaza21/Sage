//! Disk reload synchronization on repository changes for `CodeDocument`.

use std::io::ErrorKind;
use std::time::Duration;

use gpui::{Context, SharedString};
use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{BufferRebaseRequest, BufferSnapshotRequest, EditorSaveResult};
use sage_editor::DiskFileStat;

use sage_gpui_core::runtime::BackendRuntime;

use super::code_document::{CodeDocument, DocumentEvent, SaveReason};
use super::code_options::{DiskSyncOutcome, inspect_and_chunk_display, rope_eq_str};

const READ_AGAIN_AFTER: Duration = Duration::from_secs(5);

pub(super) fn save_outcome_with_stat(
    runtime: BackendRuntime,
    project_id: String,
    request: Result<BufferSnapshotRequest, BufferRebaseRequest>,
    reason: SaveReason,
) -> (AppResult<EditorSaveResult>, Option<DiskFileStat>) {
    let result = match request {
        Err(req) => runtime.save_editor_document_direct_with_stat(
            &project_id,
            BufferSnapshotRequest {
                resource: req.resource,
                base: req.expected_disk,
                line_ending: req.line_ending,
                encoding: req.encoding,
                content: req.content,
                revision: req.revision,
            },
        ),
        Ok(req) if reason == SaveReason::Auto => {
            runtime.save_editor_text_as_typed_direct_with_stat(&project_id, req)
        }
        Ok(req) => runtime.save_editor_document_direct_with_stat(&project_id, req),
    };
    match result {
        Ok((saved, stat)) => (Ok(saved), stat),
        Err(err) => (Err(err), None),
    }
}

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
        let fp = self.doc_base.as_ref().map(|b| b.fingerprint.clone());
        let prev_stat = self.last_disk_stat;
        let stamp = (self.edit_seq, self.doc_revision, fp);
        self.disk_sync_task = Some(self.file_work(
            move |runtime, project_id, file| {
                let current_stat = runtime
                    .stat_editor_file_on_disk(&project_id, &file)
                    .ok()
                    .flatten();
                let fast_unchanged =
                    matches!((prev_stat, current_stat), (Some(a), Some(b)) if a == b);
                let (mut unreadable, mut was_not_read) = (None, false);
                let (stat, document, large_file, display_override, is_deleted) = if fast_unchanged {
                    (current_stat, None, None, None, false)
                } else {
                    let opened = runtime.open_editor_document_with_stat(&project_id, &file);
                    let (document, stat) = match opened {
                        Ok((doc, stat)) => (Some(doc), stat.or(current_stat)),
                        Err(err) => {
                            unreadable = not_text(&err);
                            was_not_read = could_not_read(&err);
                            (None, current_stat)
                        }
                    };
                    let (large_file, display_override) = match &document {
                        Some(d) => {
                            let (lf, disp) = inspect_and_chunk_display(&d.buffer.content);
                            (Some(lf), disp)
                        }
                        None => (None, None),
                    };
                    let root = runtime.project_root_path(&project_id, &file.root_id);
                    let is_deleted = document.is_none()
                        && root.is_some_and(|root| {
                            root.is_dir() && !root.join(&file.relative_path).exists()
                        });
                    (stat, document, large_file, display_override, is_deleted)
                };
                let diff = runtime.git_file_diff(&project_id, &file).ok();
                DiskSyncOutcome {
                    fast_unchanged,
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
        self.last_diff = outcome.diff;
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
