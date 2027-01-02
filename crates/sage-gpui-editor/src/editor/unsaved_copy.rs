//! Off-UI-thread unsaved recovery copies (`#1403`) with zero-duplicate quit coalescing (`#1443`).

use std::time::Duration;

use gpui::Context;
use sage_core::error::{AppError, AppResult};
use sage_domain::editor::BufferSnapshotRequest;
use sage_domain::resource::ResourceRef;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::code_document::CodeDocument;
use super::code_tab_bar::file_basename;
use super::snapshot_cache::materialize_rope_snapshot;

const TYPING_PAUSE: Duration = Duration::from_secs(1);
const AUTO_SAVE_STAGGER_PAUSE: Duration = Duration::from_millis(2_500);
const LONGEST_WAIT: Duration = Duration::from_secs(5);

impl CodeDocument {
    pub(super) fn forget_stored_text(&mut self, resource: ResourceRef, cx: &mut Context<Self>) {
        self.copy.next_revision();
        self.copy.invalidate_persisted();
        let (pid, runtime) = self.project_and_runtime(cx);
        cx.background_executor()
            .spawn(async move {
                if let Err(err) = runtime.discard_unsaved_text(&pid, &resource) {
                    tracing::warn!(%err, "failed to forget the unsaved text of a moved file");
                }
            })
            .detach();
    }

    pub(super) fn discard_and_close(&mut self, cx: &mut Context<Self>) {
        self.auto_save_task = None;
        self.copy.next_revision();
        self.copy.invalidate_persisted();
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

    pub(super) fn keep_copy_soon(&mut self, cx: &mut Context<Self>) {
        if !self.dirty {
            self.forget_copy(cx);
            return;
        }
        if self.copy.persisted_content_rev == Some(self.content_revision) {
            self.copy.task = None;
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
        self.copy.invalidate_persisted();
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

    pub(super) fn finish_at_quit(
        &mut self,
        cx: &mut Context<Self>,
    ) -> impl Future<Output = ()> + use<> {
        let kept = self.keep_untitled_at_quit(cx);
        async move {
            if let Some(kept) = kept {
                let _ = kept.await;
            }
        }
    }

    pub(super) fn keep_before_quit(&mut self, cx: &mut Context<Self>) {
        if let Some(kept) = self.keep_untitled_at_quit(cx) {
            (self.state).update(cx, |state, _| state.wait_before_quit(kept, None));
        }
    }

    /// Flushes an untitled document's latest dirty revision off the UI thread on quit (`#1403`)
    /// without duplicating an already-persisted or in-flight write for the same revision (`#1443`).
    fn keep_untitled_at_quit(&mut self, cx: &mut Context<Self>) -> Option<JoinHandle<bool>> {
        if !self.resource.is_untitled() {
            return None;
        }
        let content_rev = self.content_revision;
        if self.copy.persisted_content_rev == Some(content_rev) {
            self.copy.task = None;
            return None;
        }
        let (_, runtime) = self.project_and_runtime(cx);
        if let Some((in_flight_rev, mut rx)) = self.copy.in_flight_write.clone()
            && in_flight_rev == content_rev
        {
            self.copy.task = None;
            return Some(runtime.finish_before_quit(async move {
                let ok = rx
                    .wait_for(|done| done.is_some())
                    .await
                    .ok()
                    .and_then(|done| *done)
                    .unwrap_or(false);
                if ok {
                    Ok(())
                } else {
                    Err(AppError::InvalidRequest(
                        "in-flight untitled recovery write failed".into(),
                    ))
                }
            }));
        }
        if self.copy.task.take().is_none() && !self.dirty {
            return None;
        }
        let keep = self.next_copy(cx)?;
        let (tx, rx) = watch::channel(None);
        self.copy.in_flight_write = Some((content_rev, rx));
        let keep = runtime.tokio_handle().spawn_blocking(move || {
            let res = keep();
            let _ = tx.send(Some(res.is_ok()));
            res
        });
        Some(runtime.finish_before_quit(async move {
            keep.await
                .map_err(|error| AppError::InvalidRequest(error.to_string()))?
        }))
    }

    fn next_copy(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<impl FnOnce() -> AppResult<()> + Send + 'static> {
        let base = self.doc_base.clone().filter(|_| self.can_save())?;
        let revision = self.copy.next_revision();
        self.copy.exists = true;
        let latest = self.copy.latest_revision.clone();
        let (project_id, runtime) = self.project_and_runtime(cx);
        let resource = self.resource.clone();
        let captured = self.capture_revision();
        let (line_ending, encoding) = (self.doc_line_ending.clone(), self.encoding);
        Some(move || {
            let content = materialize_rope_snapshot(&captured);
            let request = BufferSnapshotRequest {
                resource,
                base,
                line_ending,
                encoding,
                content: content.to_string(),
                revision,
            };
            runtime.keep_unsaved_text(&project_id, request, &latest)
        })
    }

    fn keep_copy(&mut self, cx: &mut Context<Self>) {
        let content_rev = self.content_revision;
        if self.copy.persisted_content_rev == Some(content_rev) {
            self.copy.task = None;
            return;
        }
        if self
            .copy
            .in_flight_write
            .as_ref()
            .is_some_and(|(rev, _)| *rev == content_rev)
        {
            return;
        }
        let Some(keep) = self.next_copy(cx) else {
            return;
        };
        let (_, runtime) = self.project_and_runtime(cx);
        let (tx, rx) = watch::channel(None);
        self.copy.in_flight_write = Some((content_rev, rx));
        let handle = runtime.tokio_handle().spawn_blocking(move || {
            let res = keep();
            let _ = tx.send(Some(res.is_ok()));
            res
        });
        self.copy.task = Some(cx.spawn(async move |this, cx| {
            let kept = match handle.await {
                Ok(res) => res,
                Err(err) => Err(AppError::InvalidRequest(err.to_string())),
            };
            let failure = kept.err().map(|err| err.public_message());
            let _ = this.update(cx, |document, cx| {
                document.copy.task = None;
                if document
                    .copy
                    .in_flight_write
                    .as_ref()
                    .is_some_and(|(rev, _)| *rev == content_rev)
                {
                    document.copy.in_flight_write = None;
                }
                if failure.is_none() {
                    document.copy.persisted_content_rev = Some(content_rev);
                }
                document.state.update(cx, |state, _| {
                    state.note_untitled_kept(&document.tab_id, failure.is_none());
                });
                let told = std::mem::replace(&mut document.copy.told_failure, failure.clone());
                if let Some(reason) = failure.filter(|reason| told.as_ref() != Some(reason)) {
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
}
