//! Document load, off-UI snapshot save (`#1403`), compact save receipt (`#1399`),
//! range-edit submission (`#1400`), and chunked transfer routing (`#1401`) for `CodeDocument`.

use std::sync::Arc;

use gpui::{AppContext as _, Context, SharedString, Task};
use sage_core::error::AppResult;
use sage_domain::editor::{DocumentVersion, EditorDocument};
use sage_domain::resource::ResourceRef;
use sage_editor::{ABSENT_FINGERPRINT, DiskFileStat};

use sage_gpui_core::runtime::{BackendRuntime, EditorSaveOutcome, EditorSaveSubmission};
use sage_gpui_core::state::EditorTabKind;

use super::code_document::{CodeDocument, DocumentEvent, SaveReason};
use super::code_options::{LargeFileProfile, LockedText, inspect_and_chunk_display};
use super::snapshot_cache::materialize_rope_snapshot;

type LoadedPayload = (
    EditorDocument,
    Option<(String, String)>,
    Option<DiskFileStat>,
    LargeFileProfile,
    Option<LockedText>,
);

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
            let (document, stat) = runtime.open_editor_document_with_stat(&project_id, &file)?;
            let on_disk = if document.dirty {
                runtime
                    .read_editor_disk_baseline(&project_id, &file)?
                    .map(|baseline| (baseline.content, baseline.line_ending))
            } else {
                None
            };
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
        self.dirty = document.dirty;
        if document.dirty {
            self.base_edits.mark_overflow();
        } else {
            self.base_edits.reset();
        }
        self.unreadable = None;
        self.was_not_read = false;
        self.replace_text(text, cx);
        self.copy
            .loaded(self.doc_revision, document.dirty, self.content_revision);
        self.sync_tab_dirty(self.dirty, cx);
    }

    pub(super) const fn is_display_locked(&self) -> bool {
        self.large_file.chunked_single_line || self.display_override.is_some()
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
        let captured = self.capture_revision();
        let saved_content_base = self.saved_content.clone();
        let base_edits = self.base_edits.clone();
        let saved_edit_seq = self.edit_seq;
        let line_ending = self.doc_line_ending.clone();
        let encoding = self.next_encoding.take().unwrap_or(self.encoding);
        let can_range = !rebase_overwrite
            && version.fingerprint != ABSENT_FINGERPRINT
            && !self.has_other_line_ending()
            && self.encoding == encoding;
        let revision = self.copy.next_revision();
        let saved_to = self.resource.clone();
        self.save_task = Some(self.file_work(
            move |runtime, project_id, resource| {
                let content = materialize_rope_snapshot(&captured);
                let supports_range = match runtime.host_for_project(&project_id) {
                    sage_host_protocol::id::HostId::Remote(iid) => runtime
                        .remote_host_capabilities(iid)
                        .is_some_and(|c| c.editor_range_save),
                    sage_host_protocol::id::HostId::Local => false,
                };
                let range_edits = (supports_range && can_range)
                    .then(|| base_edits.build_submission(&saved_content_base, &content))
                    .flatten();
                let submission = EditorSaveSubmission {
                    resource,
                    base: version,
                    line_ending,
                    encoding,
                    content: Arc::clone(&content),
                    revision,
                    as_typed: reason == SaveReason::Auto,
                    rebase_overwrite,
                    range_edits,
                };
                match runtime.save_editor_submission_with_stat(&project_id, submission) {
                    Ok((outcome, stat)) => (Ok(outcome), stat, content),
                    Err(err) => (Err(err), None, content),
                }
            },
            move |view, (outcome, stat, submitted), cx| {
                view.saving = false;
                view.save_task = None;
                let next_save = view.next_save.take();
                let is_saved = match &outcome {
                    Ok(EditorSaveOutcome::CompactReceipt(r)) => r.outcome != "conflict",
                    Ok(EditorSaveOutcome::Full(s)) => s.outcome != "conflict",
                    Err(_) => false,
                };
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
                view.apply_save_outcome(outcome, &saved_to, submitted, saved_edit_seq, reason, cx);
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

    pub(super) fn project_and_runtime(&self, cx: &Context<Self>) -> (String, BackendRuntime) {
        (self.project_id.clone(), self.state.read(cx).runtime.clone())
    }
}
