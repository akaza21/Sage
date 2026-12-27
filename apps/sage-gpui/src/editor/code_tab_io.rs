use gpui::{AppContext as _, Context, SharedString, Task};
use gpui_component::Rope;
use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{
    BufferRebaseRequest, BufferSnapshotRequest, DocumentVersion, EditorDocument, EditorSaveResult,
};
use sage_domain::resource::ResourceRef;
use sage_editor::{ABSENT_FINGERPRINT, DiskFileStat};

use crate::runtime::BackendRuntime;
use crate::state::EditorTabKind;

use super::code_document::{CodeDocument, DocumentEvent, DocumentRope, SaveReason};
use super::code_options::{LargeFileProfile, LockedText, inspect_and_chunk_display, rope_eq_str};
use super::code_tab_bar::file_basename;
use crate::ui::toast;

type LoadedPayload = (
    EditorDocument,
    Option<(String, String)>,
    Option<DiskFileStat>,
    LargeFileProfile,
    Option<LockedText>,
);

use super::code_tab_sync::save_outcome_with_stat;

impl CodeDocument {
    pub(super) fn file_work<T: Send + 'static>(
        &self,
        work: impl FnOnce(BackendRuntime, String, ResourceRef) -> T + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Task<()> {
        let (project_id, runtime) = self.project_and_runtime(cx);
        let file = self.resource.clone();
        cx.spawn(async move |this, cx| {
            let work = cx.background_spawn(async move { work(runtime, project_id, file) });
            let result = work.await;
            let _ = this.update(cx, |document, cx| {
                done(document, result, cx);
                cx.notify();
            });
        })
    }

    pub(super) fn spawn_load_document(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        let load = |runtime: BackendRuntime,
                    project_id: String,
                    file: ResourceRef|
         -> AppResult<LoadedPayload> {
            let document = runtime.open_editor_document(&project_id, &file)?;
            let on_disk = if document.dirty {
                runtime
                    .read_editor_disk_baseline(&project_id, &file)?
                    .map(|baseline| (baseline.content, baseline.line_ending))
            } else {
                None
            };
            let stat = runtime
                .stat_editor_file_on_disk(&project_id, &file)
                .ok()
                .flatten();
            let (large_file, display_override) =
                inspect_and_chunk_display(&document.buffer.content);
            Ok((document, on_disk, stat, large_file, display_override))
        };
        self.load_task = Some(self.file_work(
            load,
            |view, loaded, cx| {
                view.loading = false;
                view.load_task = None;
                match loaded {
                    Ok((document, on_disk, stat, large_file, display_override)) => {
                        view.load_error = None;
                        view.long_lines_editable |=
                            document.dirty && large_file.chunked_single_line;
                        view.take_size(large_file, display_override);
                        view.last_disk_stat = stat;
                        view.take_document(document, on_disk, cx);
                    }
                    Err(err) => view.load_error = Some(err.public_message()),
                }
            },
            cx,
        ));
    }

    pub(super) fn take_document(
        &mut self,
        document: EditorDocument,
        on_disk: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        self.conflict = document.conflict.is_some().then_some(document.disk);
        let text = SharedString::from(document.buffer.content);
        (self.saved_content, self.saved_line_ending) = match on_disk {
            Some((saved, line_ending)) => (saved.into(), line_ending),
            None if document.dirty => (SharedString::default(), "none".into()),
            None => (text.clone(), document.line_ending.clone()),
        };
        self.doc_base = Some(document.base);
        self.doc_line_ending = document.line_ending;
        self.encoding = document.encoding;
        self.doc_revision = document.buffer.revision;
        self.last_doc_rev = self.doc_revision;
        self.copy.loaded(self.doc_revision, document.dirty);
        self.dirty = document.dirty;
        self.replace_text(text, cx);
        self.sync_tab_dirty(self.dirty, cx);
    }

    pub(super) fn refresh_git_gutter(&mut self, cx: &mut Context<Self>) {
        self.gutter_task = Some(self.file_work(
            |runtime, project_id, file| runtime.git_file_diff(&project_id, &file).ok(),
            |view, diff, cx| {
                view.gutter_task = None;
                view.last_diff = diff;
                cx.emit(DocumentEvent::GutterChanged);
            },
            cx,
        ));
    }

    pub(super) fn sync_tab_dirty(&self, dirty: bool, cx: &mut Context<Self>) {
        let tab_id = self.tab_id.clone();
        self.state.update(cx, |st, cx| {
            for tab in st.every_editor_tab_mut().filter(|t| t.id == tab_id) {
                if let EditorTabKind::File {
                    dirty: tab_dirty, ..
                } = &mut tab.kind
                {
                    *tab_dirty = dirty;
                }
            }
            cx.notify();
        });
    }

    pub(super) fn save(&mut self, reason: SaveReason, cx: &mut Context<Self>) {
        if self.load_error.is_some() {
            return;
        }
        if self.resource.is_untitled() {
            return self.save_as(reason, cx);
        }
        if self.saving {
            self.next_save = self.next_save.max(Some(reason));
            return;
        }
        let Some(base) = self.doc_base.clone() else {
            return;
        };
        self.run_save_op(reason, false, base, cx);
    }

    pub(super) fn overwrite_on_conflict(&mut self, cx: &mut Context<Self>) {
        if self.load_error.is_some() || self.saving {
            return;
        }
        let Some(expected_disk) = self.conflict.clone() else {
            return;
        };
        self.run_save_op(SaveReason::Asked, true, expected_disk, cx);
    }

    fn run_save_op(
        &mut self,
        reason: SaveReason,
        rebase_overwrite: bool,
        version: DocumentVersion,
        cx: &mut Context<Self>,
    ) {
        self.saving = true;
        self.disk_sync_task = None;
        let asked_for = self.resource.clone();
        self.save_task = Some(cx.spawn(async move |this, cx| {
            let _ = this.update(cx, |document, cx| {
                if document.resource != asked_for {
                    document.forget_stored_text(asked_for, cx);
                }
                document.write_text(reason, rebase_overwrite, version, cx);
            });
        }));
        cx.notify();
    }

    fn write_text(
        &mut self,
        reason: SaveReason,
        rebase_overwrite: bool,
        version: DocumentVersion,
        cx: &mut Context<Self>,
    ) {
        let content = self.text.to_string();
        let saved_edit_seq = self.edit_seq;
        let line_ending = self.doc_line_ending.clone();
        let encoding = self.next_encoding.take().unwrap_or(self.encoding);
        let revision = self.copy.next_revision();
        let saved_to = self.resource.clone();
        self.save_task = Some(self.file_work(
            move |runtime, project_id, resource| {
                let req = if rebase_overwrite {
                    Err(BufferRebaseRequest {
                        resource,
                        expected_disk: version,
                        line_ending,
                        encoding,
                        content,
                        revision,
                    })
                } else {
                    Ok(BufferSnapshotRequest {
                        resource,
                        base: version,
                        line_ending,
                        encoding,
                        content,
                        revision,
                    })
                };
                save_outcome_with_stat(runtime, project_id, req, reason)
            },
            move |view, (outcome, stat), cx| {
                view.saving = false;
                view.save_task = None;
                let next_save = view.next_save.take();
                let is_saved = matches!(&outcome, Ok(saved) if saved.outcome != "conflict");
                let same_resource = view.resource == saved_to;
                if !same_resource && !is_saved {
                    view.forget_stored_text(saved_to, cx);
                    view.next_encoding.get_or_insert(encoding);
                    view.save(next_save.map_or(reason, |next| next.max(reason)), cx);
                    return;
                }
                if is_saved {
                    view.encoding = encoding;
                } else {
                    view.next_encoding = None;
                }
                view.copy.exists = !is_saved;
                let outcome = outcome.map_err(|err| err.public_message());
                view.apply_save_outcome(outcome, saved_edit_seq, reason, cx);
                if is_saved && same_resource {
                    view.last_disk_stat = stat;
                }
                view.keep_copy_soon(cx);
                if let Some(next) = next_save.filter(|_| is_saved)
                    && (view.dirty || next > reason || view.next_encoding.is_some())
                {
                    view.save(next, cx);
                }
            },
            cx,
        ));
        cx.notify();
    }

    pub(super) fn forget_stored_text(&mut self, resource: ResourceRef, cx: &mut Context<Self>) {
        self.copy.next_revision();
        let (pid, runtime) = self.project_and_runtime(cx);
        cx.background_executor()
            .spawn(async move {
                if let Err(err) = runtime.discard_unsaved_text(&pid, &resource) {
                    tracing::warn!(%err, "failed to forget the unsaved text of a moved file");
                }
            })
            .detach();
    }

    pub(super) fn apply_save_outcome(
        &mut self,
        outcome: Result<EditorSaveResult, String>,
        saved_edit_seq: u64,
        reason: SaveReason,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(saved) if saved.outcome == "conflict" => {
                let is_still_gone = self.show_conflict(saved.document.disk);
                let was_told = std::mem::take(&mut self.is_deleted);
                if was_told && is_still_gone && reason != SaveReason::Auto {
                    return self.overwrite_on_conflict(cx);
                }
                self.tell_failure(
                    "Save conflict: the file changed or was deleted outside Sage.".to_owned(),
                    cx,
                );
            }
            Ok(saved) => {
                self.is_deleted = false;
                self.last_disk_stat = None;
                let saved_text = SharedString::from(saved.document.buffer.content);
                if saved_edit_seq == self.edit_seq && !rope_eq_str(&self.text, &saved_text) {
                    let new_rope = Rope::from(saved_text.as_ref());
                    let ranges =
                        super::code_tab_follow::changed_ranges_rope(&self.text.0, &new_rope);
                    self.undo_history
                        .record_edit(&self.text.0, &new_rope, ranges);
                    self.undo_history.break_coalescing();
                    self.text = DocumentRope(new_rope);
                    self.loaded_shared = Some(saved_text.clone());
                    self.content_revision = self.content_revision.wrapping_add(1);
                    cx.emit(DocumentEvent::Edited {
                        source_view: cx.entity_id(),
                        revision: self.content_revision,
                    });
                }
                if saved_edit_seq == self.edit_seq {
                    self.undo_history.stamp_tip(&self.text.0);
                }
                let is_typed_since = !rope_eq_str(&self.text, &saved_text);
                self.saved_content = saved_text;
                self.doc_base = Some(saved.document.base);
                let line_ending = saved.document.line_ending;
                self.saved_line_ending.clone_from(&line_ending);
                if saved_edit_seq == self.edit_seq && line_ending != "none" {
                    self.doc_line_ending = line_ending;
                }
                let still_dirty = is_typed_since || self.has_other_line_ending();
                self.doc_revision = saved.document.buffer.revision;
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
            Err(err) => {
                let told_before =
                    std::mem::replace(&mut self.auto_save_failed, reason == SaveReason::Auto);
                if reason != SaveReason::Auto || !told_before {
                    self.tell_failure(format!("Save failed: {err}"), cx);
                    self.copy.told_failure = Some(err);
                }
            }
        }
    }

    pub(super) fn tell_failure(&mut self, words: String, cx: &mut Context<Self>) {
        let message = self.state.update(cx, |state, cx| {
            cx.notify();
            state.add_message(words, true, false)
        });
        self.failure_messages.push(message);
    }

    pub(super) fn show_conflict(&mut self, on_disk: DocumentVersion) -> bool {
        let is_deleted = on_disk.fingerprint == ABSENT_FINGERPRINT;
        self.conflict = Some(on_disk);
        is_deleted
    }

    pub(super) fn reload_from_disk(&mut self, cx: &mut Context<Self>) {
        self.confirm_revert = false;
        self.copy.next_revision();
        self.load_task = Some(self.file_work(
            |runtime, project_id, file| runtime.discard_editor_document(&project_id, &file),
            |view, reloaded, cx| {
                view.load_task = None;
                match reloaded {
                    Ok(document) if document.conflict.is_some() => {
                        view.show_conflict(document.disk);
                        let words = "This file was deleted outside Sage. Your text is still here.";
                        toast(&view.state, words, true, cx);
                    }
                    Ok(document) => {
                        let (large_file, display_override) =
                            inspect_and_chunk_display(&document.buffer.content);
                        view.take_size(large_file, display_override);
                        view.last_disk_stat = None;
                        view.take_document(document, None, cx);
                        view.refresh_git_gutter(cx);
                    }
                    Err(err) => view.tell_not_discarded(&err, cx),
                }
            },
            cx,
        ));
    }

    pub(super) fn discard_and_close(&mut self, cx: &mut Context<Self>) {
        self.auto_save_task = None;
        self.copy.next_revision();
        self.load_task = Some(self.file_work(
            |runtime, project_id, file| runtime.discard_unsaved_text(&project_id, &file),
            |view, discarded, cx| {
                view.load_task = None;
                if let Err(err) = discarded {
                    return view.tell_not_discarded(&err, cx);
                }
                view.dirty = false;
                view.sync_tab_dirty(false, cx);
                let tab_id = view.tab_id.clone();
                view.state.update(cx, |st, cx| {
                    st.remember_closed_tab(&tab_id);
                    st.close_editor_tab(&tab_id, cx);
                });
            },
            cx,
        ));
    }

    fn tell_not_discarded(&self, err: &AppError, cx: &mut Context<Self>) {
        let words = format!("Discard failed: {}", err.public_message());
        toast(&self.state, words, true, cx);
    }

    pub(super) fn project_and_runtime(&self, cx: &Context<Self>) -> (String, BackendRuntime) {
        (self.project_id.clone(), self.state.read(cx).runtime.clone())
    }
}
