use std::ffi::OsStr;
use std::path::Path;

use sage_core::error::{AppError, AppResult};
use sage_domain::resource::ResourceRef;

use super::super::{Workspace, text_read::open_workspace_text_file};

const MAX_COPIES: usize = 100;

fn copy_name(name: &str, copy: usize) -> String {
    let path = Path::new(name);
    let stem = path.file_stem().and_then(OsStr::to_str).unwrap_or(name);
    let ending = &name[stem.len()..];
    match copy {
        0 => name.to_owned(),
        1 => format!("{stem} copy{ending}"),
        _ => format!("{stem} copy {copy}{ending}"),
    }
}

impl Workspace {
    pub fn copy_file(
        &self,
        source: &ResourceRef,
        into: &Self,
        folder: &ResourceRef,
    ) -> AppResult<ResourceRef> {
        let source_path = self.validate_resource(source, false)?;
        let name = source_path.rsplit('/').next().unwrap_or(&source_path);
        for copy in 0..MAX_COPIES {
            let mut original =
                open_workspace_text_file(self.root(), self.root_identity(), &source_path, None)?;
            let mut written = Ok(());
            let created = into.create_empty_file_with(
                folder,
                &copy_name(name, copy),
                |_| Ok(()),
                |mut file| {
                    written = std::io::copy(&mut original, &mut file)
                        .and_then(|_| file.set_permissions(original.metadata()?.permissions()));
                    file.sync_all()
                },
                |workspace, resource| workspace.list_directory(resource),
            );
            let created = match created {
                Err(AppError::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    continue;
                }
                created => created?,
            };
            if let Err(error) = written {
                if created.resource_confirmed {
                    std::fs::remove_file(into.root().join(&created.resource.relative_path))?;
                }
                return Err(error.into());
            }
            return Ok(created.resource);
        }
        Err(AppError::InvalidRequest(format!(
            "there are already {MAX_COPIES} copies of {name} in this folder"
        )))
    }
}
