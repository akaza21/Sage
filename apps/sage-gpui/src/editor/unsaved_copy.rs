use std::sync::atomic::Ordering;
use std::time::Duration;

use gpui::{AppContext as _, Context};
use sage_core::error::AppResult;
use sage_domain::editor::BufferSnapshotRequest;
use sage_domain::resource::ResourceRef;

use super::code_document::{CodeDocument, SaveReason};
use super::code_tab_bar::file_basename;

const TYPING_PAUSE: Duration = Duration::from_secs(1);
const AUTO_SAVE_STAGGER_PAUSE: Duration = Duration::from_millis(2_500);
const LONGEST_WAIT: Duration = Duration::from_secs(5);

impl CodeDocument {
    pub(super) fn keep_copy_soon(&mut self, cx: &mut Context<Self>) {
        if !self.dirty {
            self.forget_copy(cx);
            return;
        }
        let now = cx.background_executor().now();
        let since = *self.copy.waiting_since.get_or_insert(now);
        let latest = (since + LONGEST_WAIT).saturating_duration_since(now);
        let pause = if !self.resource.is_untitled() && self.uses_after_delay_auto_save(cx) {
            AUTO_SAVE_STAGGER_PAUSE
        } else {
            TYPING_PAUSE
        };
        self.copy.task = Some(cx.spawn(async move |this, cx| {
            let wait = pause.min(latest);
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |document, cx| document.keep_copy(cx));
        }));
    }

    fn forget_copy(&mut self, cx: &mut Context<Self>) {
        let revision = self.copy.next_revision();
        if !std::mem::take(&mut self.copy.exists) {
            return;
        }
        let latest = self.copy.latest_revision.clone();
        let (project_id, runtime) = self.project_and_runtime(cx);
        let file = self.resource.clone();
        cx.background_executor()
            .spawn(async move {
                let forgotten = runtime.forget_unsaved_text(&project_id, &file, revision, &latest);
                if let Err(err) = forgotten {
                    tracing::warn!(%err, "failed to forget the copy of unsaved text");
                }
            })
            .detach();
    }

    pub(super) fn keep_untitled_at_quit(&mut self, cx: &mut Context<Self>) {
        if self.resource.is_untitled()
            && self.copy.task.is_some()
            && let Some(keep) = self.next_copy(cx)
            && let Err(err) = keep()
        {
            tracing::warn!(%err, "failed to keep the text of an untitled file while quitting");
        }
    }

    fn next_copy(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<impl FnOnce() -> AppResult<()> + use<>> {
        let base = self.doc_base.clone().filter(|_| self.can_save())?;
        let revision = self.copy.next_revision();
        self.copy.exists = true;
        let latest = self.copy.latest_revision.clone();
        let (project_id, runtime) = self.project_and_runtime(cx);
        let (resource, text) = (self.resource.clone(), self.text.clone());
        let (line_ending, encoding) = (self.doc_line_ending.clone(), self.encoding);
        Some(move || {
            let request = BufferSnapshotRequest {
                resource,
                base,
                line_ending,
                encoding,
                content: text.to_string(),
                revision,
            };
            runtime.keep_unsaved_text(&project_id, request, &latest)
        })
    }

    fn keep_copy(&mut self, cx: &mut Context<Self>) {
        let Some(keep) = self.next_copy(cx) else {
            return;
        };
        self.copy.task = Some(cx.spawn(async move |this, cx| {
            let kept = cx.background_spawn(async move { keep() }).await;
            let failure = kept.err().map(|err| err.public_message());
            let _ = this.update(cx, |document, cx| {
                document.copy.task = None;
                document.state.update(cx, |state, _| {
                    state.note_untitled_kept(&document.tab_id, failure.is_none());
                });
                let told = std::mem::replace(&mut document.copy.told_failure, failure.clone());
                if let Some(reason) = failure.filter(|reason| told.as_ref() != Some(reason))
                {
                    let name = file_basename(&document.resource.relative_path);
                    let words = format!(
                        "Sage could not keep a copy of the unsaved text in {name}: {}. Save it, or it is lost if Sage stops.",
                        reason.trim_end_matches('.')
                    );
                    document.tell_failure(words, cx);
                }
            });
        }));
    }

    pub(super) fn follow_moved_file(
        &mut self,
        tab_id: String,
        resource: ResourceRef,
        cx: &mut Context<Self>,
    ) {
        if self.resource == resource {
            return;
        }
        self.tab_id = tab_id;
        let old = std::mem::replace(&mut self.resource, resource);
        self.lsp.close();
        self.lsp_gen.fetch_add(1, Ordering::AcqRel);
        self.disk_sync_task = None;
        self.sync_lsp_loaded(false, cx);
        self.read_symbols(cx);
        self.refresh_git_gutter(cx);
        if self.loading || self.load_error.is_some() {
            return self.spawn_load_document(cx);
        }
        if !self.saving {
            self.forget_stored_text(old, cx);
            self.keep_copy_soon(cx);
            if self.conflict.take().is_some() && !std::mem::take(&mut self.is_deleted) {
                self.save(SaveReason::Asked, cx);
            }
        }
    }
}
