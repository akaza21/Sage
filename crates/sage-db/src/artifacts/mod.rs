mod annotations;
mod queries;
mod read;
mod schema;
#[cfg(test)]
mod tests;
mod types;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

use rusqlite::Connection;
use sage_core::error::{AppError, AppResult};

use crate::connections::open_private;
use crate::error::SqliteResultExt;
pub use sage_core::artifacts::{
    ArtifactAnnotation, ArtifactKind, ArtifactRecord, ArtifactSummary, ArtifactVersionSummary,
    CreateAnnotationInput, CreateArtifactInput, UpdateArtifactInput,
};

#[derive(Debug, Clone)]
pub struct ArtifactStore {
    connection: Arc<Mutex<Connection>>,
    files_root: Option<Arc<PathBuf>>,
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
        let connection = open_private(profile_dir, "artifacts.db")?;
        schema::configure_connection(&connection)?;
        let files_root = profile_dir.join("artifacts");
        schema::ensure_directory_no_alias(&files_root)?;
        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
            files_root: Some(Arc::new(files_root)),
        })
    }

    pub fn open_in_memory() -> AppResult<Self> {
        let connection = Connection::open_in_memory().db()?;
        schema::configure_connection(&connection)?;
        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
            files_root: None,
        })
    }

    pub fn files_root(&self) -> Option<&Path> {
        self.files_root.as_deref().map(PathBuf::as_path)
    }

    pub fn create_artifact(&self, input: &CreateArtifactInput) -> AppResult<ArtifactRecord> {
        let mut record = queries::create_artifact(&mut *self.lock()?, input)?;
        self.mirror_and_attach_path(&mut record)?;
        Ok(record)
    }

    pub fn update_artifact(&self, input: &UpdateArtifactInput) -> AppResult<ArtifactRecord> {
        let mut record = queries::update_artifact(&mut *self.lock()?, input)?;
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

    pub fn list_annotations(
        &self,
        project_id: &str,
        chat_id: &str,
        artifact_id: &str,
    ) -> AppResult<Vec<ArtifactAnnotation>> {
        annotations::list_annotations(&*self.lock()?, project_id, chat_id, artifact_id)
    }

    pub fn create_annotation(
        &self,
        input: &CreateAnnotationInput,
    ) -> AppResult<ArtifactAnnotation> {
        annotations::create_annotation(&mut *self.lock()?, input)
    }

    pub fn purge_chat(&self, project_id: &str, chat_id: &str) -> AppResult<usize> {
        let deleted = queries::purge_chat(&*self.lock()?, project_id, chat_id)?;
        if let Some(root) = &self.files_root {
            schema::remove_chat_mirror_dir(root, project_id, chat_id)?;
        }
        Ok(deleted)
    }

    fn lock(&self) -> AppResult<MutexGuard<'_, Connection>> {
        self.connection
            .lock()
            .map_err(|_| AppError::InvalidRequest("artifact store lock poisoned".into()))
    }

    fn mirror_and_attach_path(&self, record: &mut ArtifactRecord) -> AppResult<()> {
        let Some(root) = &self.files_root else {
            return Ok(());
        };
        let path = schema::write_artifact_mirror(
            root,
            &record.summary.project_id,
            &record.summary.chat_id,
            &record.summary.id,
            record.summary.kind,
            &record.content,
        )?;
        record.summary.file_path = Some(path.to_string_lossy().into_owned());
        Ok(())
    }

    fn existing_file_path(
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
