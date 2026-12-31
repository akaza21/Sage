mod annotations;
mod blobs;
mod catalog;
mod cleanup;
mod cleanup_orphan;
mod queries;
mod read;
mod schema;
mod store_ext;
#[cfg(test)]
mod tests;
mod types;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
};

use rusqlite::Connection;
use sage_core::error::{AppError, AppResult};

pub use self::blobs::{BlobRangeChunk, BlobReadChunk};
pub use self::catalog::{ArtifactListCursor, ArtifactListPage, ChatArtifactOverview};
pub use self::cleanup::ArtifactCleanupPreview;
pub use self::cleanup_orphan::OrphanReconcileReport;
use crate::error::SqliteResultExt;
pub use sage_core::artifacts::{
    ArtifactAnnotation, ArtifactKind, ArtifactMediaManifest, ArtifactRecord, ArtifactSummary,
    ArtifactVersionSummary, CreateAnnotationInput, CreateArtifactInput, UpdateArtifactInput,
};

/// Counts of performed vs skipped on-disk mirror writes on `ArtifactStore` (#1389).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ArtifactMirrorStats {
    pub writes: u64,
    pub skips: u64,
}

#[derive(Debug, Clone)]
pub struct ArtifactStore {
    connection: Arc<Mutex<Connection>>,
    files_root: Option<Arc<PathBuf>>,
    in_memory_blobs: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    mirror_writes: Arc<AtomicU64>,
    mirror_skips: Arc<AtomicU64>,
}

impl ArtifactStore {
    pub fn open_for_database_path(database_path: &Path) -> AppResult<Self> {
        if database_path == Path::new(":memory:") {
            return Self::open_in_memory();
        }
        let profile_dir = database_path.parent().ok_or_else(|| {
            AppError::InvalidRequest("database path must have a parent directory".into())
        })?;
        Self::open_in_directory(profile_dir)
    }

    pub fn open_in_directory(profile_dir: &Path) -> AppResult<Self> {
        let db_path = profile_dir.join("artifacts.db");
        schema::reject_sidecar_aliases(&db_path)?;
        let connection = Connection::open(&db_path).db()?;
        schema::configure_connection(&connection)?;
        let files_root = profile_dir.join("artifacts");
        schema::ensure_directory_no_alias(&files_root)?;
        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
            files_root: Some(Arc::new(files_root)),
            in_memory_blobs: Arc::new(Mutex::new(HashMap::new())),
            mirror_writes: Arc::new(AtomicU64::new(0)),
            mirror_skips: Arc::new(AtomicU64::new(0)),
        })
    }

    pub fn open_in_memory() -> AppResult<Self> {
        let connection = Connection::open_in_memory().db()?;
        schema::configure_connection(&connection)?;
        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
            files_root: None,
            in_memory_blobs: Arc::new(Mutex::new(HashMap::new())),
            mirror_writes: Arc::new(AtomicU64::new(0)),
            mirror_skips: Arc::new(AtomicU64::new(0)),
        })
    }

    pub fn mirror_write_stats(&self) -> ArtifactMirrorStats {
        ArtifactMirrorStats {
            writes: self.mirror_writes.load(Ordering::Relaxed),
            skips: self.mirror_skips.load(Ordering::Relaxed),
        }
    }

    pub fn store_media_blob(
        &self,
        bytes: &[u8],
        ext_hint: Option<&str>,
    ) -> AppResult<ArtifactMediaManifest> {
        blobs::store_media_blob(self.files_root(), &self.in_memory_blobs, bytes, ext_hint)
    }

    pub fn read_media_blob(
        &self,
        sha256: &str,
        ext: &str,
        offset: u64,
        max_bytes: usize,
    ) -> AppResult<BlobReadChunk> {
        blobs::read_media_blob(
            self.files_root(),
            &self.in_memory_blobs,
            sha256,
            ext,
            offset,
            max_bytes,
        )
    }

    /// Reads a single validated byte range with a `version_tag` without assembling the whole blob.
    pub fn read_media_blob_range(
        &self,
        sha256: &str,
        ext: &str,
        offset: u64,
        max_bytes: usize,
    ) -> AppResult<BlobRangeChunk> {
        blobs::read_media_blob_range(
            self.files_root(),
            &self.in_memory_blobs,
            sha256,
            ext,
            offset,
            max_bytes,
        )
    }

    pub fn resolve_media_blob_path(&self, sha256: &str, ext: &str) -> AppResult<Option<PathBuf>> {
        blobs::resolve_media_blob_path(self.files_root(), sha256, ext)
    }

    pub fn files_root(&self) -> Option<&Path> {
        self.files_root.as_deref().map(PathBuf::as_path)
    }

    pub fn create_artifact(&self, input: &CreateArtifactInput) -> AppResult<ArtifactRecord> {
        let mut connection = self.lock()?;
        let mut record = queries::create_artifact(&mut connection, input)?;
        drop(connection);
        self.mirror_and_attach_path(&mut record)?;
        Ok(record)
    }

    pub fn create_media_artifact(
        &self,
        input: &CreateArtifactInput,
        bytes: &[u8],
        ext_hint: Option<&str>,
    ) -> AppResult<ArtifactRecord> {
        let mut connection = self.lock()?;
        let manifest =
            blobs::store_media_blob(self.files_root(), &self.in_memory_blobs, bytes, ext_hint)?;
        let mut media_input = input.clone();
        media_input.content = manifest.to_json_string()?;
        let mut record = match queries::create_artifact(&mut connection, &media_input) {
            Ok(record) => record,
            Err(err) => {
                if let (Some(sha), Some(ext)) =
                    (manifest.sha256.as_deref(), manifest.ext.as_deref())
                {
                    let _ = blobs::prune_unreferenced_blobs(
                        &connection,
                        self.files_root.as_deref().map(PathBuf::as_path),
                        &self.in_memory_blobs,
                        &[(sha.to_owned(), ext.to_owned())],
                    );
                }
                return Err(err);
            }
        };
        drop(connection);
        self.mirror_and_attach_path(&mut record)?;
        Ok(record)
    }

    pub fn update_artifact(&self, input: &UpdateArtifactInput) -> AppResult<ArtifactRecord> {
        let mut connection = self.lock()?;
        let mut record = queries::update_artifact(&mut connection, input)?;
        drop(connection);
        self.mirror_and_attach_path(&mut record)?;
        Ok(record)
    }

    pub fn list_artifacts(
        &self,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<Vec<ArtifactSummary>> {
        let connection = self.lock()?;
        let mut items = read::list_artifacts(&connection, project_id, chat_id)?;
        for item in &mut items {
            item.file_path = self.existing_file_path(project_id, chat_id, &item.id, item.kind)?;
        }
        Ok(items)
    }

    pub fn search_artifacts(&self, query: &str, limit: usize) -> AppResult<Vec<ArtifactSummary>> {
        self.search_artifacts_filtered(query, limit, |_, _| true)
    }

    pub fn search_artifacts_filtered(
        &self,
        query: &str,
        limit: usize,
        keep: impl Fn(&str, &str) -> bool,
    ) -> AppResult<Vec<ArtifactSummary>> {
        let connection = self.lock()?;
        let mut items = read::search_artifacts_filtered(&connection, query, limit, keep)?;
        for item in &mut items {
            item.file_path =
                self.existing_file_path(&item.project_id, &item.chat_id, &item.id, item.kind)?;
        }
        Ok(items)
    }

    pub fn read_artifact(
        &self,
        project_id: &str,
        chat_id: &str,
        artifact_id: &str,
        version: Option<i64>,
    ) -> AppResult<ArtifactRecord> {
        let connection = self.lock()?;
        let mut record =
            read::read_artifact(&connection, project_id, chat_id, artifact_id, version)?;
        record.summary.file_path =
            self.existing_file_path(project_id, chat_id, &record.summary.id, record.summary.kind)?;
        Ok(record)
    }

    pub fn purge_chat(&self, project_id: &str, chat_id: &str) -> AppResult<usize> {
        let mut connection = self.lock()?;
        let blob_keys = blobs::collect_chat_blob_keys(&connection, project_id, chat_id)?;
        let deleted = queries::purge_chat(&mut connection, project_id, chat_id)?;
        blobs::prune_unreferenced_blobs(
            &connection,
            self.files_root.as_deref().map(PathBuf::as_path),
            &self.in_memory_blobs,
            &blob_keys,
        )?;
        drop(connection);
        if let Some(root) = &self.files_root {
            schema::remove_chat_mirror_dir(root, project_id, chat_id)?;
        }
        Ok(deleted)
    }

    pub fn move_chat(
        &self,
        source_project_id: &str,
        target_project_id: &str,
        chat_id: &str,
    ) -> AppResult<usize> {
        let mut connection = self.lock()?;
        let moved = queries::move_chat(
            &mut connection,
            source_project_id,
            target_project_id,
            chat_id,
        )?;
        drop(connection);
        if moved > 0
            && let Some(root) = &self.files_root
        {
            schema::move_chat_mirror_dir(root, source_project_id, target_project_id, chat_id)?;
        }
        Ok(moved)
    }

    /// Checkpoints and truncates `artifacts.db`'s WAL and switches to DELETE mode
    /// on clean exit. Returns `true` when checkpoint completed with `busy == 0`.
    pub fn checkpoint_and_close(&self) -> bool {
        if self.files_root.is_none() {
            return true;
        }
        let Ok(conn) = self.lock() else {
            return false;
        };
        let busy = conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                row.get::<_, i64>(0)
            })
            .map(|flag| flag != 0)
            .unwrap_or(true);
        let _ = conn.pragma_update(None, "journal_mode", "DELETE");
        !busy
    }

    pub(super) fn lock(&self) -> AppResult<MutexGuard<'_, Connection>> {
        self.connection
            .lock()
            .map_err(|_| AppError::InvalidRequest("artifact store lock poisoned".into()))
    }

    fn mirror_and_attach_path(&self, record: &mut ArtifactRecord) -> AppResult<()> {
        let Some(root) = &self.files_root else {
            return Ok(());
        };
        let outcome = schema::write_artifact_mirror(
            root,
            &record.summary.project_id,
            &record.summary.chat_id,
            &record.summary.id,
            record.summary.kind,
            &record.content,
        )?;
        if outcome.wrote {
            self.mirror_writes.fetch_add(1, Ordering::Relaxed);
        } else {
            self.mirror_skips.fetch_add(1, Ordering::Relaxed);
        }
        record.summary.file_path = Some(outcome.path.to_string_lossy().into_owned());
        Ok(())
    }

    pub(super) fn existing_file_path(
        &self,
        project_id: &str,
        chat_id: &str,
        id: &str,
        kind: ArtifactKind,
    ) -> AppResult<Option<String>> {
        let Some(root) = &self.files_root else {
            return Ok(None);
        };
        let path = schema::resolve_artifact_path(root, project_id, chat_id, id, kind)?;
        Ok(Some(path.to_string_lossy().into_owned()))
    }
}
