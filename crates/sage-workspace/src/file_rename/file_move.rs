use sage_core::error::{AppError, AppResult};
use sage_domain::resource::ResourceRef;

use super::{Workspace, platform, validate_new_file_path};

impl Workspace {
    pub fn move_file(&self, source: &ResourceRef, folder: &ResourceRef) -> AppResult<ResourceRef> {
        let source_path = self.validate_resource(source, false)?;
        let folder_path = self.validate_resource(folder, true)?;
        let (parent_path, name) = source_path
            .rsplit_once('/')
            .unwrap_or(("", source_path.as_str()));
        if parent_path == folder_path {
            return Err(AppError::InvalidRequest(
                "the file is already in this folder".into(),
            ));
        }
        let relative_path = validate_new_file_path(&folder_path, name)?;
        let held = |relative_path| platform::ParentAuthority {
            root: self.root(),
            expected_root: self.root_identity(),
            relative_path,
        };
        platform::move_file_noreplace(held(parent_path), held(&folder_path), name).map_err(
            |error| match error {
                AppError::Io(io) if io.kind() == std::io::ErrorKind::AlreadyExists => {
                    AppError::InvalidRequest(format!("{relative_path} already exists"))
                }
                error => error,
            },
        )?;
        Ok(ResourceRef {
            root_id: self.root_id().into(),
            relative_path,
        })
    }
}
