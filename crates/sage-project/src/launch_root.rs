use std::{
    fs,
    path::{Path, PathBuf},
};

use sage_core::error::{AppError, AppResult};

use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId, SageRootId};
use sage_workspace::{RootIdentity, Workspace, root_identity_path};

#[derive(Debug, thiserror::Error)]
pub enum ProjectRootAcquisitionError {
    #[error(transparent)]
    Intent(#[from] AppError),
    #[error(
        "This agent works with one folder only, and this project has several. Choose an agent that takes several, such as Antigravity or OpenCode."
    )]
    SeveralFolders,
    #[error("project folder is missing, moved or changed: {0}")]
    Folder(AppError),
}

impl From<ProjectRootAcquisitionError> for AppError {
    fn from(error: ProjectRootAcquisitionError) -> Self {
        match error {
            ProjectRootAcquisitionError::SeveralFolders => {
                AppError::InvalidRequest(error.to_string())
            }
            ProjectRootAcquisitionError::Intent(error)
            | ProjectRootAcquisitionError::Folder(error) => error,
        }
    }
}

/// It has no path-based production constructor and is intentionally not Clone.
pub struct ProjectRootAuthority {
    project_id: SageProjectId,
    generation: ProjectGeneration,
    root_id: SageRootId,
    canonical_path: PathBuf,
    identity: RootIdentity,
    directory: fs::File,
}

impl ProjectRootAuthority {
    pub fn acquire(
        workspace: Workspace,
        project_id: SageProjectId,
        generation: ProjectGeneration,
        root_id: SageRootId,
    ) -> AppResult<Self> {
        if workspace.project_id() != project_id.as_str() || workspace.root_id() != root_id.as_str()
        {
            return Err(AppError::InvalidRequest(
                "workspace identity does not match the selected project root".into(),
            ));
        }
        let directory = open_directory(workspace.root())?;
        let identity = workspace.root_identity();
        if directory_identity(&directory)? != identity {
            return Err(AppError::InvalidRequest(
                "project root identity changed while authority was acquired".into(),
            ));
        }
        let authority = Self {
            project_id,
            generation,
            root_id,
            canonical_path: workspace.root().to_owned(),
            identity,
            directory,
        };
        authority.revalidate()?;
        Ok(authority)
    }

    pub fn scope(&self) -> (&SageProjectId, ProjectGeneration, &SageRootId) {
        (&self.project_id, self.generation, &self.root_id)
    }

    pub fn as_path(&self) -> &Path {
        &self.canonical_path
    }

    /// The retained root directory, so a launch can enter it by descriptor
    /// rather than by a path that could be replaced after revalidation.
    pub fn directory(&self) -> &fs::File {
        &self.directory
    }

    pub fn identity_bytes(&self) -> [u8; 24] {
        self.identity.stable_bytes()
    }

    pub fn revalidate(&self) -> AppResult<()> {
        let canonical = self.canonical_path.canonicalize().map_err(|_| {
            AppError::InvalidRequest("selected project root is missing or unavailable".into())
        })?;
        if sage_core::win32_path::authority_path_key(&canonical)
            != sage_core::win32_path::authority_path_key(&self.canonical_path)
            || !canonical.is_dir()
        {
            return Err(AppError::InvalidRequest(
                "selected project root is no longer canonical".into(),
            ));
        }
        if directory_identity(&self.directory)? != self.identity
            || root_identity_path(&self.canonical_path)? != self.identity
        {
            return Err(AppError::InvalidRequest(
                "selected project root identity changed before process launch".into(),
            ));
        }
        Ok(())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(
        project_id: SageProjectId,
        generation: ProjectGeneration,
        root_id: SageRootId,
        root: &Path,
    ) -> AppResult<Self> {
        let workspace = Workspace::open(project_id.as_str(), root_id.as_str(), root)?;
        Self::acquire(workspace, project_id, generation, root_id)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn adopt_foreign_root_identity_for_test(&mut self, other_root: &Path) -> AppResult<()> {
        let foreign = root_identity_path(other_root)?;
        if foreign == self.identity {
            return Err(AppError::InvalidRequest(
                "foreign test root must resolve to a distinct root identity".into(),
            ));
        }
        self.identity = foreign;
        Ok(())
    }
}

#[cfg(unix)]
fn open_directory(root: &Path) -> AppResult<fs::File> {
    Ok(fs::File::open(root)?)
}

#[cfg(unix)]
fn directory_identity(directory: &fs::File) -> AppResult<RootIdentity> {
    sage_workspace::root_identity_metadata(&directory.metadata()?)
}

#[cfg(windows)]
fn open_directory(root: &Path) -> AppResult<fs::File> {
    use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    Ok(OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        // Omitting FILE_SHARE_DELETE retains the selected directory name and
        // prevents ordinary rename/delete substitution until launch finishes.
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(root)?)
}

#[cfg(windows)]
fn directory_identity(directory: &fs::File) -> AppResult<RootIdentity> {
    sage_workspace::root_identity_file(directory)
}

#[cfg(not(any(unix, windows)))]
fn open_directory(_root: &Path) -> AppResult<fs::File> {
    Err(AppError::Unsupported(
        "safe project root authority is unsupported on this platform".into(),
    ))
}

#[cfg(not(any(unix, windows)))]
fn directory_identity(_directory: &fs::File) -> AppResult<RootIdentity> {
    Err(AppError::Unsupported(
        "safe project root authority is unsupported on this platform".into(),
    ))
}
