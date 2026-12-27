use std::fs;

use sage_core::error::AppResult;
use sage_db::{
    database::{Database, DatabaseOptions},
    physical_storage::StorageLimits,
};
use sage_domain::{
    editor::{
        BufferSnapshotAck, BufferSnapshotRequest, EditorDocument, EditorSaveResult,
        PersistedEditorBuffer, ReplaceRecord, TextEncoding,
    },
    resource::ResourceRef,
};
use sage_editor::{EditorPersistence, open_document, save_direct};
use sage_test_support::temp_dir::TestTempDir;
use sage_workbench_store::{
    EditorBufferStore, ProjectCreateStore, READER_BUSY_TIMEOUT, ReplaceRecordStore,
};
use sage_workspace::Workspace;

pub(super) struct Fixture {
    pub(super) root: TestTempDir,
    _db_dir: TestTempDir,
    pub(super) workspace: Workspace,
    pub(super) store: SqliteTestStore,
}

impl Fixture {
    pub(super) fn new() -> Self {
        let root = TestTempDir::new("sage-editor");
        let db_dir = TestTempDir::new("sage-editor-db");
        let db_path = db_dir.join("sage.db");
        let (connection, anchor) = sage_acp_store::open_or_migrate(&db_path)
            .unwrap()
            .into_parts();
        let db = Database::open(
            &db_path,
            connection,
            anchor,
            DatabaseOptions {
                reader_busy_timeout: READER_BUSY_TIMEOUT,
                storage_limits: StorageLimits::production(),
            },
        )
        .unwrap();
        let project = db.create_project_from_root(root.path()).unwrap();
        let workspace = Workspace::open(&project.id, &project.roots[0].id, root.path()).unwrap();
        Self {
            root,
            _db_dir: db_dir,
            workspace,
            store: SqliteTestStore(db),
        }
    }

    pub(super) fn resource(&self, path: &str) -> ResourceRef {
        ResourceRef {
            root_id: self.workspace.root_id().into(),
            relative_path: path.into(),
        }
    }

    pub(super) fn open(&self, path: &str) -> AppResult<EditorDocument> {
        open_document(&self.store, &self.workspace, &self.resource(path))
    }

    pub(super) fn save(&self, path: &str) -> AppResult<EditorSaveResult> {
        let encoding = self.open(path)?.encoding;
        self.save_with(path, encoding)
    }

    pub(super) fn save_with(
        &self,
        path: &str,
        encoding: TextEncoding,
    ) -> AppResult<EditorSaveResult> {
        let doc = self.open(path)?;
        let req = BufferSnapshotRequest {
            resource: doc.resource,
            base: doc.base,
            line_ending: doc.line_ending,
            encoding,
            content: doc.buffer.content,
            revision: doc.buffer.revision.max(1),
        };
        save_direct(&self.store, &self.workspace, req)
    }

    pub(super) fn snapshot_request(&self, path: &str, content: &str) -> BufferSnapshotRequest {
        let doc = self.open(path).unwrap();
        BufferSnapshotRequest {
            resource: doc.resource,
            base: doc.base,
            line_ending: doc.line_ending,
            encoding: doc.encoding,
            content: content.into(),
            revision: doc.buffer.revision + 1,
        }
    }

    pub(super) fn assert_no_temps(&self) {
        let mut entries = fs::read_dir(self.root.path()).unwrap();
        assert!(entries.all(|entry| {
            !entry
                .unwrap()
                .path()
                .extension()
                .is_some_and(|ext| ext == "tmp")
        }));
    }
}

/// Real SQLite persistence adapter (no fake/mock store): drives the actual
/// `sage-workbench-store` schema, revision-ordering guards, and dirty-buffer caps.
pub(super) struct SqliteTestStore(Database);

impl EditorPersistence for SqliteTestStore {
    fn editor_buffer(
        &self,
        project: &str,
        resource: &ResourceRef,
    ) -> AppResult<Option<PersistedEditorBuffer>> {
        self.0.editor_buffer(project, resource)
    }

    fn dirty_editor_buffers(
        &self,
        project: &str,
        root: Option<&str>,
    ) -> AppResult<Vec<PersistedEditorBuffer>> {
        self.0.dirty_editor_buffers(project, root)
    }

    fn persist_editor_buffer(
        &self,
        project: &str,
        request: &BufferSnapshotRequest,
        fingerprint: &str,
    ) -> AppResult<BufferSnapshotAck> {
        self.0
            .persist_editor_buffer(project, request, &request.content, fingerprint)
    }

    fn rebase_editor_buffer(
        &self,
        project: &str,
        request: &BufferSnapshotRequest,
        fingerprint: &str,
    ) -> AppResult<BufferSnapshotAck> {
        self.0
            .rebase_editor_buffer(project, request, &request.content, fingerprint)
    }

    fn apply_clean_editor_snapshot(
        &self,
        project: &str,
        request: &BufferSnapshotRequest,
    ) -> AppResult<BufferSnapshotAck> {
        self.0.apply_clean_editor_snapshot(project, request)
    }

    fn set_editor_pending_temp(
        &self,
        project: &str,
        resource: &ResourceRef,
        temp: &str,
    ) -> AppResult<()> {
        self.0.set_editor_pending_temp(project, resource, temp)
    }

    fn clear_editor_pending_temp(&self, project: &str, resource: &ResourceRef) -> AppResult<()> {
        self.0.clear_editor_pending_temp(project, resource)
    }

    fn delete_editor_buffer(&self, project: &str, resource: &ResourceRef) -> AppResult<()> {
        self.0.delete_editor_buffer(project, resource)
    }

    fn record_replace_in_progress(
        &self,
        project: &str,
        buffer: &PersistedEditorBuffer,
    ) -> AppResult<()> {
        self.0.record_replace_in_progress(project, buffer)
    }

    fn delete_replace_record(&self, project: &str, record: &ReplaceRecord) -> AppResult<()> {
        self.0.delete_replace_record(project, record)
    }

    fn neutralize_replace_record(
        &self,
        project: &str,
        record: &ReplaceRecord,
        original: &str,
        original_fingerprint: &str,
    ) -> AppResult<()> {
        self.0
            .neutralize_replace_record(project, record, original, original_fingerprint)
    }

    fn keep_replace_as_unsaved(&self, project: &str, record: &ReplaceRecord) -> AppResult<()> {
        self.0.keep_replace_as_unsaved(project, record)
    }
}
