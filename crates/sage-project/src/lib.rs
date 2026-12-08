mod identity;
mod launch_root;

use std::path::{Path, PathBuf};

use sage_core::error::{AppError, AppResult};

pub use identity::conservative_overlap_key;
pub use launch_root::{ProjectRootAcquisitionError, ProjectRootAuthority};

pub const MAX_PROJECTS: i64 = 64;
pub const MAX_ROOTS_PER_PROJECT: i64 = 8;

#[derive(Debug, Clone)]
pub struct RootRecord {
    pub id: String,
    pub project_id: String,
    pub absolute_path: PathBuf,
    pub ordinal: i64,
}

pub fn persisted_path_text(path: &Path) -> AppResult<&str> {
    path.to_str().ok_or_else(|| {
        AppError::InvalidRequest(
            "selected project root is not valid UTF-8 and cannot be persisted".into(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId, SageRootId};
    use sage_workspace::Workspace;

    #[test]
    fn authority_acquires_valid_workspace_and_rejects_mismatched_scope() {
        let dir = sage_test_support::test_paths::temp_dir()
            .join(format!("sage-project-r3-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let project_id = SageProjectId::parse("project-1".to_string()).unwrap();
        let other_project_id = SageProjectId::parse("project-2".to_string()).unwrap();
        let root_id = SageRootId::parse("root-1".to_string()).unwrap();

        let workspace = Workspace::open(project_id.as_str(), root_id.as_str(), &dir).unwrap();
        let authority = ProjectRootAuthority::acquire(
            workspace,
            project_id.clone(),
            ProjectGeneration::ZERO,
            root_id.clone(),
        )
        .unwrap();
        assert_eq!(
            authority.scope(),
            (&project_id, ProjectGeneration::ZERO, &root_id)
        );
        assert!(authority.revalidate().is_ok());
        assert_ne!(authority.identity_bytes(), [0; 24]);

        let mismatched = Workspace::open(project_id.as_str(), root_id.as_str(), &dir).unwrap();
        assert!(
            ProjectRootAuthority::acquire(
                mismatched,
                other_project_id,
                ProjectGeneration::ZERO,
                root_id,
            )
            .is_err()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn authority_identity_preserves_case_while_overlap_key_folds_case() {
        let base = std::env::temp_dir().canonicalize().unwrap();
        let upper = base.join("Repo");
        let lower = base.join("repo");
        assert_ne!(
            sage_core::win32_path::authority_path_key(&upper),
            sage_core::win32_path::authority_path_key(&lower)
        );
        assert_eq!(
            conservative_overlap_key(&upper),
            conservative_overlap_key(&lower)
        );
    }
}
