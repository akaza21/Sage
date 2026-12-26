use std::sync::{Arc, MutexGuard, PoisonError, atomic::AtomicBool};

use sage_core::error::AppResult;
use sage_domain::editor::{BufferSnapshotRequest, EditorSaveResult};
use sage_domain::file_operations::{GitFileMutationAction, TrashResourceKind};
use sage_domain::resource::ResourceRef;
use sage_editor::{DiskBaseline, DiskFileStat, read_disk_baseline, save_direct, stat_disk_file};
use sage_workbench_store::EditorBufferStore as _;
use sage_workspace::resource_trash::ResourceTrashMarker;

use crate::runtime::BackendRuntime;

impl BackendRuntime {
    pub fn create_workspace_file(
        &self,
        project_id: &str,
        parent: &ResourceRef,
        basename: &str,
    ) -> AppResult<ResourceRef> {
        let workspace = self.workspace_for_root(project_id, &parent.root_id)?;
        let committed = Arc::new(AtomicBool::new(false));
        let commit = workspace.create_empty_file_observed(parent, basename, committed);
        self.after_workspace_edit(project_id, commit.map(|commit| commit.resource))
    }

    pub fn create_workspace_folder(
        &self,
        project_id: &str,
        parent: &ResourceRef,
        basename: &str,
    ) -> AppResult<ResourceRef> {
        let workspace = self.workspace_for_root(project_id, &parent.root_id)?;
        let committed = Arc::new(AtomicBool::new(false));
        let commit = workspace.create_directory_observed(parent, basename, committed);
        self.after_workspace_edit(project_id, commit.map(|commit| commit.resource))
    }

    pub(super) fn one_save_or_move(&self) -> MutexGuard<'_, ()> {
        let turn = self.inner.saves_and_moves.lock();
        turn.unwrap_or_else(PoisonError::into_inner)
    }

    pub fn rename_workspace_entry(
        &self,
        project_id: &str,
        source: &ResourceRef,
        basename: &str,
    ) -> AppResult<ResourceRef> {
        let _turn = self.one_save_or_move();
        let workspace = self.workspace_for_root(project_id, &source.root_id)?;
        let renamed = workspace.rename_entry(source, basename).and_then(|target| {
            let database = self.database();
            if let Err(error) = database.move_unsaved_editor_text(project_id, source, &target) {
                let path = &source.relative_path;
                workspace.rename_entry(&target, path.rsplit('/').next().unwrap_or(path))?;
                return Err(error);
            }
            Ok(target)
        });
        self.after_workspace_edit(project_id, renamed)
    }

    pub fn move_workspace_file(
        &self,
        project_id: &str,
        source: &ResourceRef,
        folder: &ResourceRef,
    ) -> AppResult<ResourceRef> {
        let _turn = self.one_save_or_move();
        let workspace = self.workspace_for_root(project_id, &source.root_id)?;
        self.after_workspace_edit(project_id, workspace.move_file(source, folder))
    }

    pub fn copy_workspace_file(
        &self,
        project_id: &str,
        source: &ResourceRef,
        folder: &ResourceRef,
    ) -> AppResult<ResourceRef> {
        let from = self.workspace_for_root(project_id, &source.root_id)?;
        let into = self.workspace_for_root(project_id, &folder.root_id)?;
        self.after_workspace_edit(project_id, from.copy_file(source, &into, folder))
    }

    pub fn check_folder_can_be_trashed(
        &self,
        project_id: &str,
        folder: &ResourceRef,
    ) -> AppResult<()> {
        self.workspace_for_root(project_id, &folder.root_id)?
            .resource_trash_identity(folder, TrashResourceKind::EmptyFolder)
            .map(drop)
    }

    /// Returns false, and does nothing, when the person must confirm first.
    pub fn git_resolve_conflict(
        &self,
        project_id: &str,
        file: &ResourceRef,
        action: GitFileMutationAction,
        confirmed: bool,
    ) -> AppResult<bool> {
        let workspace = self.workspace_for_root(project_id, &file.root_id)?;
        let question = sage_git::conflict::needs_question(&workspace, file, action);
        if self.inner.tokio.block_on(question)? {
            if !confirmed {
                return Ok(false);
            }
            if action != GitFileMutationAction::MarkResolved {
                self.trash_workspace_resource(project_id, file, false)?;
            }
        }
        self.git_mutate_file(project_id, file, action)?;
        Ok(true)
    }

    pub fn trash_workspace_resource(
        &self,
        project_id: &str,
        source: &ResourceRef,
        is_dir: bool,
    ) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, &source.root_id)?;
        let kind = if is_dir {
            TrashResourceKind::EmptyFolder
        } else {
            TrashResourceKind::File
        };
        let identity = workspace.resource_trash_identity(source, kind)?;
        let marker = Arc::new(ResourceTrashMarker::default());
        let trashed = workspace.trash_resource_observed(source, kind, identity, marker);
        self.after_workspace_edit(project_id, trashed.map(|_| ()))
    }

    pub fn read_editor_disk_baseline(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<Option<DiskBaseline>> {
        if resource.is_untitled() {
            return Ok(None);
        }
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        read_disk_baseline(&workspace, resource)
    }

    pub fn stat_editor_file_on_disk(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<Option<DiskFileStat>> {
        if resource.is_untitled() {
            return Ok(None);
        }
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        stat_disk_file(&workspace, resource)
    }

    pub fn save_editor_document_direct(
        &self,
        project_id: &str,
        mut request: BufferSnapshotRequest,
    ) -> AppResult<EditorSaveResult> {
        request.content = self.save_format(project_id)?.format(&request.content);
        self.save_editor_text_as_typed_direct(project_id, request)
    }

    pub fn save_editor_text_as_typed_direct(
        &self,
        project_id: &str,
        request: BufferSnapshotRequest,
    ) -> AppResult<EditorSaveResult> {
        let _turn = self.one_save_or_move();
        let workspace = self.workspace_for_root(project_id, &request.resource.root_id)?;
        let store = super::DbEditorStore(&self.inner.database);
        let saved = save_direct(&store, &workspace, request);
        if matches!(&saved, Ok(result) if result.outcome == "saved") {
            self.after_workspace_edit(project_id, saved)
        } else {
            saved
        }
    }
}
