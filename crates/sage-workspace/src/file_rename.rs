use sage_core::error::{AppError, AppResult};
use sage_domain::resource::ResourceRef;

use super::{Workspace, file_create::validate_new_file_path};

pub(super) mod platform;

impl Workspace {
    /// Renames a file, or a folder with everything in it. Nothing is ever replaced.
    pub fn rename_entry(&self, source: &ResourceRef, name: &str) -> AppResult<ResourceRef> {
        let source_path = self.validate_resource(source, false)?;
        let (folder, old_name) = source_path.rsplit_once('/').unwrap_or(("", &source_path));
        if name == old_name {
            return Err(AppError::InvalidRequest(
                "the new name is the same as the old one".into(),
            ));
        }
        let relative_path = validate_new_file_path(folder, name)?;
        platform::rename_noreplace(self.held(folder), self.held(folder), (old_name, name), true)?;
        Ok(self.at(relative_path))
    }

    pub fn move_file(&self, source: &ResourceRef, folder: &ResourceRef) -> AppResult<ResourceRef> {
        let source_path = self.validate_resource(source, false)?;
        let folder_path = self.validate_resource(folder, true)?;
        let (parent_path, name) = source_path.rsplit_once('/').unwrap_or(("", &source_path));
        if parent_path == folder_path {
            return Err(AppError::InvalidRequest(
                "the file is already in this folder".into(),
            ));
        }
        let relative_path = validate_new_file_path(&folder_path, name)?;
        let (from, to) = (self.held(parent_path), self.held(&folder_path));
        platform::rename_noreplace(from, to, (name, name), false).map_err(|error| match error {
            AppError::Io(io) if io.kind() == std::io::ErrorKind::AlreadyExists => {
                AppError::InvalidRequest(format!("{relative_path} already exists"))
            }
            error => error,
        })?;
        Ok(self.at(relative_path))
    }

    fn held<'a>(&'a self, relative_path: &'a str) -> platform::ParentAuthority<'a> {
        platform::ParentAuthority {
            root: self.root(),
            expected_root: self.root_identity(),
            relative_path,
        }
    }

    fn at(&self, relative_path: String) -> ResourceRef {
        ResourceRef {
            root_id: self.root_id().into(),
            relative_path,
        }
    }
}

#[cfg(test)]
mod tests;
