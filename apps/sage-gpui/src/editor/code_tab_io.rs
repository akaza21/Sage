//! Async document persistence (`open`, `save`, `rebase_and_save`, `discard`) and
//! background Git gutter diff lookup for `CodeDocument`.

use gpui::{Context, SharedString};
use sage_domain::editor::{
    BufferRebaseRequest, BufferSnapshotRequest, DocumentVersion, EditorDocument, EditorSaveResult,
};
use sage_domain::resource::ResourceRef;
use sage_editor::{ABSENT_FINGERPRINT, canonicalize_editor_content};

use crate::state::EditorTabKind;

use super::code_document::{CodeDocument, DocumentEvent, SaveReason};
use super::code_tab_bar::file_basename;
use crate::ui::toast;

/// Computes whether the editor buffer must remain dirty after an async save completes.
///
/// If the user edited the buffer while the save was in flight (`current_edit_seq != saved_edit_seq`
/// or `current_content != saved_content`), `dirty` stays `true` so newer edits are never lost.
pub fn resolve_post_save_dirty(
    saved_content: &str,
    current_content: &str,
    saved_edit_seq: u64,
    current_edit_seq: u64,
) -> bool {
    current_edit_seq != saved_edit_seq && current_content != saved_content
        || current_content != saved_content
}

impl CodeDocument {
    pub(super) fn spawn_load_document(&mut self, cx: &mut Context<Self>) {
        let (pid, runtime) = self.project_and_runtime(cx);
        let resource = self.resource.clone();
        self.loading = true;
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result: Result<(EditorDocument, Option<String>, String), String> = cx
                .background_executor()
                .spawn(async move {
                    let doc = runtime
                        .open_editor_document(&pid, &resource)
                        .map_err(|e| e.public_message())?;
                    let (baseline, line_ending) = if doc.dirty {
                        runtime
                            .read_text_file(&pid, &resource)
                            .map(|f| {
                                let text = canonicalize_editor_content(f.content, &f.line_ending);
                                (Some(text), f.line_ending)
                            })
                            .unwrap_or_else(|_| (Some(String::new()), String::new()))
                    } else {
                        (None, doc.line_ending.clone())
                    };
                    Ok((doc, baseline, line_ending))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.loading = false;
                view.load_task = None;
                match result {
                    Ok((doc, baseline, line_ending)) => {
                        (view.conflict_disk, view.conflict_message) = (None, None);
                        if doc.conflict.is_some() {
                            view.show_conflict(doc.disk);
                        }
                        let content = SharedString::from(doc.buffer.content);
                        view.saved_content = baseline.map_or_else(|| content.clone(), Into::into);
                        view.doc_base = Some(doc.base);
                        view.saved_line_ending = line_ending;
                        view.doc_line_ending = doc.line_ending;
                        view.encoding = doc.encoding;
                        view.doc_revision = doc.buffer.revision;
                        view.copy.loaded(doc.buffer.revision, doc.dirty);
                        view.dirty = doc.dirty;
                        view.load_error = None;
                        view.replace_text(content, cx);
                        view.sync_tab_dirty(doc.dirty, cx);
                    }
                    Err(err) => {
                        view.load_error = Some(err);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn refresh_git_gutter(&mut self, cx: &mut Context<Self>) {
        let (pid, runtime) = self.project_and_runtime(cx);
        let resource = self.resource.clone();
        self.gutter_task = Some(cx.spawn(async move |this, cx| {
            let diff = cx
                .background_executor()
                .spawn(async move { runtime.git_file_diff(&pid, &resource).ok() })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.gutter_task = None;
                view.last_diff = diff;
                cx.emit(DocumentEvent::GutterChanged);
                cx.notify();
            });
        }));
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
        let Some(expected_disk) = self.conflict_disk.clone() else {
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
        let (pid, runtime) = self.project_and_runtime(cx);
        let content = self.text.to_string();
        let saved_edit_seq = self.edit_seq;
        let line_ending = self.doc_line_ending.clone();
        let encoding = self.next_encoding.take().unwrap_or(self.encoding);
        let revision = self.copy.next_revision();
        let resource = self.resource.clone();
        let saved_to = resource.clone();
        self.saving = true;
        self.disk_sync_task = None;
        self.save_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    if rebase_overwrite {
                        let request = BufferRebaseRequest {
                            resource,
                            expected_disk: version,
                            line_ending,
                            encoding,
                            content,
                            revision,
                        };
                        return runtime.rebase_and_save_editor_document(&pid, request);
                    }
                    let request = BufferSnapshotRequest {
                        resource,
                        base: version,
                        line_ending,
                        encoding,
                        content,
                        revision,
                    };
                    if reason == SaveReason::Auto {
                        runtime.save_editor_text_as_typed(&pid, request)
                    } else {
                        runtime.save_editor_document(&pid, request)
                    }
                })
                .await
                .map_err(|e| e.public_message());
            let _ = this.update(cx, |view, cx| {
                view.saving = false;
                view.save_task = None;
                let next_save = view.next_save.take();
                let is_saved = matches!(&outcome, Ok(saved) if saved.outcome != "conflict");
                if view.resource != saved_to && !is_saved {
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
                view.apply_save_outcome(outcome, saved_edit_seq, reason, cx);
                view.keep_copy_soon(cx);
                if let Some(next) = next_save.filter(|_| is_saved)
                    && (view.dirty || next > reason || view.next_encoding.is_some())
                {
                    view.save(next, cx);
                }
                cx.notify();
            });
        }));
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
                let saved_text = SharedString::from(saved.document.buffer.content);
                if saved_edit_seq == self.edit_seq
                    && std::mem::replace(&mut self.text, saved_text.clone()) != saved_text
                {
                    cx.emit(DocumentEvent::Edited);
                }
                let still_dirty =
                    resolve_post_save_dirty(&saved_text, &self.text, saved_edit_seq, self.edit_seq);
                self.saved_content = saved_text;
                self.doc_base = Some(saved.document.base);
                let line_ending = saved.document.line_ending;
                self.saved_line_ending.clone_from(&line_ending);
                if saved_edit_seq == self.edit_seq && line_ending != "none" {
                    self.doc_line_ending = line_ending;
                }
                let still_dirty = still_dirty || self.has_other_line_ending();
                self.doc_revision = saved.document.buffer.revision;
                self.conflict_disk = None;
                self.conflict_message = None;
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
        let message = if is_deleted {
            "This file was deleted outside Sage. Your text is still here. Choose Keep mine to write the file again."
        } else {
            "File changed on disk since opened. Overwrite disk with your edits or Reload."
        };
        self.conflict_disk = Some(on_disk);
        self.conflict_message = Some(message.to_owned());
        is_deleted
    }

    pub(super) fn reload_from_disk(&mut self, cx: &mut Context<Self>) {
        let (pid, runtime) = self.project_and_runtime(cx);
        let resource = self.resource.clone();
        self.confirm_revert = false;
        self.copy.next_revision();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    runtime
                        .discard_editor_document(&pid, &resource)
                        .map_err(|e| e.public_message())
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.load_task = None;
                match result {
                    Ok(doc) if doc.conflict.is_some() => {
                        view.show_conflict(doc.disk);
                        toast(
                            &view.state,
                            "This file was deleted outside Sage. Your text is still here.",
                            true,
                            cx,
                        );
                    }
                    Ok(doc) => {
                        let content = SharedString::from(doc.buffer.content);
                        view.saved_content = content.clone();
                        view.doc_base = Some(doc.base);
                        view.saved_line_ending.clone_from(&doc.line_ending);
                        view.doc_line_ending = doc.line_ending;
                        view.encoding = doc.encoding;
                        view.doc_revision = doc.buffer.revision;
                        view.conflict_disk = None;
                        view.conflict_message = None;
                        view.dirty = false;
                        view.copy.exists = false;
                        view.sync_tab_dirty(false, cx);
                        view.replace_text(content, cx);
                        view.refresh_git_gutter(cx);
                    }
                    Err(err) => toast(&view.state, format!("Discard failed: {err}"), true, cx),
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn discard_and_close(&mut self, cx: &mut Context<Self>) {
        self.auto_save_task = None;
        self.copy.next_revision();
        let (pid, runtime) = self.project_and_runtime(cx);
        let resource = self.resource.clone();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let discarded = cx
                .background_executor()
                .spawn(async move { runtime.discard_unsaved_text(&pid, &resource) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.load_task = None;
                if let Err(err) = discarded {
                    toast(
                        &view.state,
                        format!("Discard failed: {}", err.public_message()),
                        true,
                        cx,
                    );
                    return;
                }
                view.dirty = false;
                view.sync_tab_dirty(false, cx);
                let tab_id = view.tab_id.clone();
                view.state.update(cx, |st, cx| {
                    st.remember_closed_tab(&tab_id);
                    st.close_editor_tab(&tab_id, cx);
                });
            });
        }));
    }

    pub(super) fn project_and_runtime(
        &self,
        cx: &Context<Self>,
    ) -> (String, crate::runtime::BackendRuntime) {
        (self.project_id.clone(), self.state.read(cx).runtime.clone())
    }
}
