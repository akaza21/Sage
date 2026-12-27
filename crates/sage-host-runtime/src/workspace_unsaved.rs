//! Unsaved editor buffer recovery, and discarding of text and new files.

use std::io::ErrorKind;
use std::sync::atomic::{AtomicU64, Ordering};

use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{BufferSnapshotRequest, EditorDocument};
use sage_domain::resource::ResourceRef;
use sage_editor::{
    discard_document, keep_untitled, recover_pending_saves, revert_document, snapshot_buffer,
};
use sage_workbench_store::EditorBufferStore as _;

use crate::local_engine::LocalHostEngine;
use crate::workspace_ops::DbEditorStore;

const MAX_KEPT_FILES: usize = 12;
const MAX_KEPT_BYTES: usize = 4 * 1024 * 1024;
const KEPT_DAYS: i64 = 90;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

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
        let kept = self.database().unsaved_editor_files(project_id)?;
        if kept.len() >= MAX_KEPT_FILES && !kept.contains(&request.resource) {
            return refuse(format!("{MAX_KEPT_FILES} other files are not saved"));
        }
        let store = DbEditorStore(self.database());
        if is_untitled {
            return keep_untitled(&store, project_id, request).map(drop);
        }
        let workspace = self.workspace_for_root(project_id, &request.resource.root_id)?;
        let path = workspace.root().join(&request.resource.relative_path);
        if std::fs::metadata(path).is_ok_and(|file| file.permissions().readonly()) {
            return Ok(());
        }
        snapshot_buffer(&store, &workspace, request).map(drop)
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
        self.database().delete_editor_buffer(project_id, resource)
    }

    pub fn quit_without_saving(&self, files: &[(String, ResourceRef)]) {
        let _turn = self.one_save_or_move();
        self.inner.is_quitting.store(true, Ordering::Release);
        for (project_id, resource) in files {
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

    pub fn finish_interrupted_saves(&self) {
        let roots = self.database().roots_with_interrupted_saves();
        let roots = roots.unwrap_or_else(|err| {
            tracing::warn!(%err, "failed to look for interrupted saves");
            Vec::new()
        });
        for (project_id, root_id) in roots {
            let _turn = self.one_save_or_move();
            let finished = self
                .workspace_for_root(&project_id, &root_id)
                .and_then(|workspace| {
                    recover_pending_saves(&DbEditorStore(self.database()), &workspace)
                });
            if let Err(err) = finished {
                tracing::warn!(%err, "failed to clean up after an interrupted save");
            }
        }
    }

    pub fn discard_editor_document(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<EditorDocument> {
        let _turn = self.one_save_or_move();
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        let store = DbEditorStore(self.database());
        revert_document(&store, &workspace, resource)
    }

    pub fn discard_unsaved_text(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        let _turn = self.one_save_or_move();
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
