use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui::{Context, Task};
use sage_domain::editor::BufferSnapshotRequest;

use super::code_document::CodeDocument;
use super::code_tab_bar::file_basename;
use crate::ui::toast;

const TYPING_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct UnsavedCopy {
    latest_revision: Arc<AtomicU64>,
    waiting_since: Option<Instant>,
    task: Option<Task<()>>,
    pub(super) exists: bool,
    told_failure: bool,
}

impl UnsavedCopy {
    pub(super) fn loaded(&mut self, revision: u64, exists: bool) {
        self.latest_revision.fetch_max(revision, Ordering::AcqRel);
        self.exists = exists;
    }

    pub(super) fn next_revision(&mut self) -> u64 {
        self.task = None;
        self.waiting_since = None;
        self.latest_revision.fetch_add(1, Ordering::AcqRel) + 1
    }
}

impl CodeDocument {
    pub(super) fn keep_copy_soon(&mut self, cx: &mut Context<Self>) {
        if !self.dirty {
            self.forget_copy(cx);
            return;
        }
        let now = cx.background_executor().now();
        let since = *self.copy.waiting_since.get_or_insert(now);
        let latest = (since + LONGEST_WAIT).saturating_duration_since(now);
        self.copy.task = Some(cx.spawn(async move |this, cx| {
            let wait = TYPING_PAUSE.min(latest);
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

    fn keep_copy(&mut self, cx: &mut Context<Self>) {
        let Some(base) = self.doc_base.clone().filter(|_| self.can_save()) else {
            return;
        };
        let revision = self.copy.next_revision();
        self.copy.exists = true;
        let latest = self.copy.latest_revision.clone();
        let (project_id, runtime) = self.project_and_runtime(cx);
        let (resource, text) = (self.resource.clone(), self.text.clone());
        let (line_ending, encoding) = (self.doc_line_ending.clone(), self.encoding);
        self.copy.task = Some(cx.spawn(async move |this, cx| {
            let kept = cx
                .background_executor()
                .spawn(async move {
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
                .await;
            let _ = this.update(cx, |document, cx| {
                let told = std::mem::replace(&mut document.copy.told_failure, kept.is_err());
                if let Err(err) = kept
                    && !told
                {
                    let name = file_basename(&document.resource.relative_path);
                    let words = format!(
                        "Sage could not keep a copy of the unsaved text in {name}: {err}. Save it, or it is lost if Sage stops."
                    );
                    toast(&document.state, words, true, cx);
                }
            });
        }));
    }
}
