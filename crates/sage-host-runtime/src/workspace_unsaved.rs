//! Unsaved editor buffer recovery, coalesced final flushes (`#1443`), and discarding of text.

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::sync::atomic::{AtomicU64, Ordering};

use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{
    BufferSnapshotRequest, EditorDocument, PersistedEditorBuffer, TextEncoding,
};
use sage_domain::resource::ResourceRef;
use sage_editor::{
    canonicalize_editor_content, discard_document, keep_untitled, recover_pending_saves,
    revert_document, snapshot_buffer,
};
use sage_workbench_store::EditorBufferStore as _;

use crate::local_engine::LocalHostEngine;
use crate::workspace_ops::DbEditorStore;

const MAX_KEPT_FILES: usize = 12;
const MAX_KEPT_BYTES: usize = 4 * 1024 * 1024;
const KEPT_DAYS: i64 = 90;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

fn normalized_stored_line_ending(line_ending: &str) -> &str {
    if line_ending == "mixed" {
        "lf"
    } else {
        line_ending
    }
}

fn stored_matches_request(
    stored: &PersistedEditorBuffer,
    request: &BufferSnapshotRequest,
    is_untitled: bool,
) -> bool {
    if stored.pending_temp_path.is_some() {
        return false;
    }
    if stored.revision > request.revision {
        return true;
    }
    if stored.base_fingerprint != request.base.fingerprint
        || stored.line_ending != normalized_stored_line_ending(&request.line_ending)
    {
        return false;
    }
    if !is_untitled && request.encoding != TextEncoding::Utf8 {
        return false;
    }
    if request.line_ending == "mixed" || !request.content.contains("\r\n") {
        stored.content == request.content
    } else {
        stored.content == canonicalize_editor_content(request.content.clone(), &request.line_ending)
    }
}

impl LocalHostEngine {
    pub fn is_resource_gone(&self, project_id: &str, resource: &ResourceRef) -> bool {
        let root = self.project_root_path(project_id, &resource.root_id);
        root.is_some_and(|root| {
            let entry = root.join(&resource.relative_path).symlink_metadata();
            entry.is_err_and(|err| err.kind() == ErrorKind::NotFound)
        })
    }

    pub(crate) fn trash_if_there(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        is_directory: bool,
    ) -> AppResult<bool> {
        match self.trash_workspace_resource(project_id, resource, is_directory) {
            Err(AppError::Io(err))
                if err.kind() == ErrorKind::NotFound
                    && self.is_resource_gone(project_id, resource) =>
            {
                Ok(false)
            }
            trashed => trashed.map(|()| true),
        }
    }

    pub fn keep_unsaved_text(
        &self,
        project_id: &str,
        request: BufferSnapshotRequest,
        latest_revision: &AtomicU64,
    ) -> AppResult<()> {
        let _turn = self.one_save_or_move();
        if latest_revision.load(Ordering::Acquire) != request.revision {
            return Ok(());
        }
        let is_untitled = request.resource.is_untitled();
        if !is_untitled && self.inner.is_quitting.load(Ordering::Acquire) {
            return Ok(());
        }
        let refuse = |why: String| Err(AppError::ResourceLimit(why));
        if request.content.len() > MAX_KEPT_BYTES {
            let limit = MAX_KEPT_BYTES / 1024 / 1024;
            return refuse(format!("the text is larger than {limit} MB"));
        }
        // Coalesce identical or superseded revisions without acquiring the SQLite writer lock.
        if let Some(stored) = self
            .database()
            .editor_buffer(project_id, &request.resource)?
            && stored_matches_request(&stored, &request, is_untitled)
        {
            return Ok(());
        }
        let kept = self.database().unsaved_editor_files(project_id)?;
        if kept.len() >= MAX_KEPT_FILES && !kept.contains(&request.resource) {
            return refuse(format!("{MAX_KEPT_FILES} other files are not saved"));
        }
        let resource = request.resource.clone();
        let store = DbEditorStore(self.database());
        if is_untitled {
            return keep_untitled(&store, project_id, request).map(drop);
        }
        let workspace = self.workspace_for_root(project_id, &request.resource.root_id)?;
        let path = workspace.root().join(&request.resource.relative_path);
        if std::fs::metadata(path).is_ok_and(|file| file.permissions().readonly()) {
            return Ok(());
        }
        let outcome = snapshot_buffer(&store, &workspace, request).map(drop);
        if outcome.is_ok() {
            self.inner
                .editor_open_cache
                .invalidate_resource(project_id, &resource);
        }
        outcome
    }

    /// Coalesces a burst of final unsaved-copy requests (such as during shutdown)
    /// to at most one write per distinct resource at its highest revision, skipping
    /// any resource whose identical canonical text is already durably persisted (`#1443`).
    /// Returns the number of durable SQLite writes performed.
    pub fn coalesce_unsaved_flushes(
        &self,
        project_id: &str,
        requests: Vec<BufferSnapshotRequest>,
    ) -> AppResult<usize> {
        let mut latest_by_resource: HashMap<ResourceRef, BufferSnapshotRequest> = HashMap::new();
        for request in requests {
            match latest_by_resource.get(&request.resource) {
                Some(existing) if existing.revision > request.revision => {}
                _ => {
                    latest_by_resource.insert(request.resource.clone(), request);
                }
            }
        }
        let mut writes = 0usize;
        for (_, request) in latest_by_resource {
            let before_gen = self.database().write_generation();
            let latest = AtomicU64::new(request.revision);
            self.keep_unsaved_text(project_id, request, &latest)?;
            if self.database().write_generation() > before_gen {
                writes += 1;
            }
        }
        Ok(writes)
    }

    pub fn forget_unsaved_text(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        revision: u64,
        latest_revision: &AtomicU64,
    ) -> AppResult<()> {
        let _turn = self.one_save_or_move();
        if latest_revision.load(Ordering::Acquire) != revision {
            return Ok(());
        }
        if self
            .database()
            .editor_buffer(project_id, resource)?
            .is_none()
        {
            return Ok(());
        }
        self.database().delete_editor_buffer(project_id, resource)
    }

    pub fn quit_without_saving(&self, files: &[(String, ResourceRef)]) {
        let _turn = self.one_save_or_move();
        self.inner.is_quitting.store(true, Ordering::Release);
        let mut seen = HashSet::with_capacity(files.len());
        for (project_id, resource) in files {
            if !seen.insert((project_id.as_str(), resource)) {
                continue;
            }
            if matches!(
                self.database().editor_buffer(project_id, resource),
                Ok(None)
            ) {
                continue;
            }
            if let Err(err) = self.database().delete_editor_buffer(project_id, resource) {
                tracing::warn!(%err, "failed to forget unsaved text while quitting");
            }
        }
    }

    pub fn forget_old_unsaved_text(&self) {
        let cutoff = sage_core::time::now_millis() - KEPT_DAYS * DAY_MS;
        if let Err(err) = self.database().drop_unsaved_editor_text_before(cutoff) {
            tracing::warn!(%err, "failed to forget old unsaved text");
        }
    }

    /// Ensures any crash-interrupted temp-file save on `(project_id, root_id)` is
    /// reconciled before an open/edit/save proceeds on that root, even when startup
    /// `finish_interrupted_saves()` is deferred post-first-frame (`#1435`).
    pub(crate) fn ensure_root_save_recovery(&self, project_id: &str, root_id: &str) {
        if self.inner.save_recovery_done.load(Ordering::Acquire) {
            return;
        }
        let key = (project_id.to_owned(), root_id.to_owned());
        let needs_root = {
            let mut pending_guard = sage_core::sync::lock(&self.inner.save_recovery_pending);
            let pending = pending_guard.get_or_insert_with(|| {
                self.database()
                    .roots_with_interrupted_saves()
                    .unwrap_or_else(|err| {
                        tracing::warn!(%err, "failed to look for interrupted saves");
                        Vec::new()
                    })
                    .into_iter()
                    .collect()
            });
            if pending.is_empty() {
                self.inner.save_recovery_done.store(true, Ordering::Release);
                return;
            }
            pending.contains(&key)
        };
        if !needs_root {
            return;
        }
        let root_lock = {
            let mut locks = sage_core::sync::lock(&self.inner.save_recovery_locks);
            std::sync::Arc::clone(locks.entry(key.clone()).or_default())
        };
        let _guard = sage_core::sync::lock(&root_lock);
        let still_pending = sage_core::sync::lock(&self.inner.save_recovery_pending)
            .as_ref()
            .is_some_and(|set| set.contains(&key));
        if !still_pending {
            return;
        }
        self.recover_root_interrupted_saves(project_id, root_id);
        let mut pending_guard = sage_core::sync::lock(&self.inner.save_recovery_pending);
        if let Some(pending) = pending_guard.as_mut() {
            pending.remove(&key);
            if pending.is_empty() {
                self.inner.save_recovery_done.store(true, Ordering::Release);
            }
        }
        sage_core::sync::lock(&self.inner.save_recovery_locks).remove(&key);
    }

    fn recover_root_interrupted_saves(&self, project_id: &str, root_id: &str) {
        let finished = self
            .workspace_for_root_raw(project_id, root_id)
            .and_then(|workspace| {
                recover_pending_saves(&DbEditorStore(self.database()), &workspace)
            });
        if let Err(err) = finished {
            tracing::warn!(%err, "failed to clean up after an interrupted save");
        }
    }

    pub fn finish_interrupted_saves(&self) {
        let roots = self
            .database()
            .roots_with_interrupted_saves()
            .unwrap_or_else(|err| {
                tracing::warn!(%err, "failed to look for interrupted saves");
                Vec::new()
            });
        for (project_id, root_id) in roots {
            let key = (project_id.clone(), root_id.clone());
            let root_lock = {
                let mut locks = sage_core::sync::lock(&self.inner.save_recovery_locks);
                std::sync::Arc::clone(locks.entry(key.clone()).or_default())
            };
            let _guard = sage_core::sync::lock(&root_lock);
            self.recover_root_interrupted_saves(&project_id, &root_id);
            if let Some(pending) = sage_core::sync::lock(&self.inner.save_recovery_pending).as_mut()
            {
                pending.remove(&key);
            }
            sage_core::sync::lock(&self.inner.save_recovery_locks).remove(&key);
        }
        *sage_core::sync::lock(&self.inner.save_recovery_pending) = Some(HashSet::new());
        self.inner.save_recovery_done.store(true, Ordering::Release);
    }

    pub fn discard_editor_document(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<EditorDocument> {
        let _turn = self.one_save_or_move();
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        let store = DbEditorStore(self.database());
        let doc = revert_document(&store, &workspace, resource)?;
        self.inner
            .editor_open_cache
            .invalidate_resource(project_id, resource);
        Ok(doc)
    }

    pub fn discard_unsaved_text(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        let _turn = self.one_save_or_move();
        self.inner
            .editor_open_cache
            .invalidate_resource(project_id, resource);
        if !resource.is_untitled()
            && let Ok(workspace) = self.workspace_for_root(project_id, &resource.root_id)
        {
            let store = DbEditorStore(self.database());
            discard_document(&store, &workspace, resource).map(drop)
        } else {
            self.database().delete_editor_buffer(project_id, resource)
        }
    }
}
