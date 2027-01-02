//! Save outcome application (`#1399` compact receipts + late-ack dirty guard), external
//! definition loading, and disk revert for `CodeDocument`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui::{AppContext as _, Context, SharedString};
use gpui_component::Rope;
use sage_core::error::AppError;
use sage_domain::editor::DocumentVersion;
use sage_domain::resource::ResourceRef;
use sage_editor::ABSENT_FINGERPRINT;

use sage_gpui_core::runtime::EditorSaveOutcome;
use sage_gpui_core::ui::toast;

use super::code_document::{CodeDocument, DocumentEvent, DocumentRope, SaveReason};
use super::code_options::{
    LARGE_FILE_DISABLE_HIGHLIGHT_BYTES, inspect_and_chunk_display, rope_eq_str,
};
use super::symbols::lsp_bridge::definitions::read_external_definition_text;
use super::symbols::lsp_bridge::lsp_doc_symbols;

const TYPING_PAUSE: Duration = Duration::from_millis(250);

impl CodeDocument {
    pub(super) fn on_lsp_watcher_event(
        &mut self,
        syms: bool,
        started: &[sage_lsp::ServerKey],
        stopped: &[sage_lsp::ServerKey],
        cx: &mut Context<Self>,
    ) {
        stopped.iter().for_each(|k| self.lsp.on_server_stopped(k));
        if syms {
            let mode = sage_gpui_core::runtime::LspRuntime::mode_from_editor_settings(
                &self.state.read(cx).editor_settings,
            );
            let snap = self.capture_revision();
            self.lsp.on_server_started(
                started,
                &self.text.0,
                snap,
                self.large_file.plain_text,
                mode,
            );
            self.read_symbols(cx);
        }
    }

    pub(super) fn read_symbols(&mut self, cx: &mut Context<Self>) {
        if self.large_file.plain_text || self.text.len() > LARGE_FILE_DISABLE_HIGHLIGHT_BYTES {
            (self.symbols_task, self.symbols, self.symbols_arc) =
                (None, Some(Vec::new()), Some(Arc::from([])));
            return;
        }
        let st = self.state.read(cx);
        let (text, path, target, rt, is_typing) = (
            self.text.0.clone(),
            self.resource.relative_path.clone(),
            self.lsp.target().map(|target| (target, self.lsp.sync())),
            st.runtime.clone(),
            self.symbols.is_some(),
        );
        self.symbols_task = Some(cx.spawn(async move |this, cx| {
            if is_typing {
                cx.background_executor().timer(TYPING_PAUSE).await;
            }
            let syms = cx
                .background_spawn(lsp_doc_symbols(rt, target, text, path))
                .await;
            let _ = this.update(cx, |doc, cx| {
                doc.symbols_arc = Some(Arc::from(syms.as_slice()));
                doc.symbols = Some(syms);
                cx.notify();
            });
        }));
    }

    pub(super) fn spawn_load_external(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.loading = true;
        self.load_task = Some(self.file_work(
            move |_, _, _| {
                let text = read_external_definition_text(&path)?;
                let (lf, disp) = inspect_and_chunk_display(&text);
                Ok((text, lf, disp))
            },
            |view, res: Result<_, String>, cx| {
                (view.loading, view.load_task) = (false, None);
                match res {
                    Ok((text, lf, disp)) => {
                        let shared = SharedString::from(text);
                        view.load_error = None;
                        view.take_size(lf, disp);
                        view.saved_content = shared.clone();
                        view.base_edits.reset();
                        view.replace_text(shared, cx);
                    }
                    Err(err) => view.load_error = Some(err),
                }
            },
            cx,
        ));
    }

    pub(super) fn apply_save_outcome(
        &mut self,
        outcome: Result<EditorSaveOutcome, String>,
        saved_to: &ResourceRef,
        submitted: Arc<str>,
        saved_edit_seq: u64,
        reason: SaveReason,
        cx: &mut Context<Self>,
    ) {
        self.was_not_read &= outcome.is_err();
        match outcome {
            Ok(EditorSaveOutcome::Full(saved)) if saved.outcome == "conflict" => {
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
            Ok(EditorSaveOutcome::CompactReceipt(receipt)) => {
                if receipt.resource != *saved_to
                    || receipt.buffer_byte_len != submitted.len() as u64
                {
                    self.read_again(cx);
                    self.tell_failure(
                        "Save receipt mismatch: reloading file state from disk.".to_owned(),
                        cx,
                    );
                    return;
                }
                let saved_text = SharedString::from(submitted);
                let is_typed_since = if saved_edit_seq == self.edit_seq {
                    self.undo_history.stamp_tip(&self.text.0);
                    self.base_edits.reset();
                    false
                } else {
                    self.base_edits.mark_overflow();
                    !rope_eq_str(&self.text, &saved_text)
                };
                self.finish_applied_save(
                    saved_text,
                    receipt.base,
                    receipt.line_ending,
                    receipt.buffer_revision,
                    saved_edit_seq,
                    is_typed_since,
                    reason,
                    cx,
                );
            }
            Ok(EditorSaveOutcome::Full(saved)) => {
                let saved_text = SharedString::from(saved.document.buffer.content);
                let transformed = saved_text.as_str() != submitted.as_ref();
                let is_typed_since = if saved_edit_seq == self.edit_seq {
                    if transformed {
                        let new_rope = Rope::from(saved_text.as_ref());
                        let ranges =
                            super::code_tab_follow::changed_ranges_rope(&self.text.0, &new_rope);
                        self.undo_history
                            .record_edit(&self.text.0, &new_rope, ranges);
                        self.undo_history.break_coalescing();
                        self.text = DocumentRope(new_rope);
                        self.snapshot_cache.clear();
                        self.loaded_shared = Some(saved_text.clone());
                        self.content_revision = self.content_revision.wrapping_add(1);
                        cx.emit(DocumentEvent::Edited {
                            source_view: cx.entity_id(),
                            revision: self.content_revision,
                        });
                    }
                    self.undo_history.stamp_tip(&self.text.0);
                    self.base_edits.reset();
                    false
                } else {
                    self.base_edits.mark_overflow();
                    !rope_eq_str(&self.text, &saved_text)
                };
                self.finish_applied_save(
                    saved_text,
                    saved.document.base,
                    saved.document.line_ending,
                    saved.document.buffer.revision,
                    saved_edit_seq,
                    is_typed_since,
                    reason,
                    cx,
                );
            }
            Err(err) => {
                let told_before =
                    std::mem::replace(&mut self.auto_save_failed, reason == SaveReason::Auto);
                if reason != SaveReason::Auto || !told_before {
                    self.tell_failure(format!("Could not save: {err}"), cx);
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

    pub(super) fn tell_not_discarded(&self, err: &AppError, cx: &mut Context<Self>) {
        let words = format!("Could not discard the changes: {}", err.public_message());
        toast(&self.state, words, true, cx);
    }
}
