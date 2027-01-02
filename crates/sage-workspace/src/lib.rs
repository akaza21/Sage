//! A Project's files on disk: root identity and validated root-relative
//! paths, bounded text reads, atomic creates, renames and Trash moves,
//! ignore rules, path globs, Quick Open's path index, and Search.
//!
//! Invariant: this crate never imports Tauri, never takes `AppState` and
//! holds no `#[tauri::command]`. The commands that read the active Project
//! from the app's state live in the app (`workspace_commands`) and call the
//! functions here with explicit arguments.

use std::{
    fs,
    path::{Component, Path, PathBuf},
    time::UNIX_EPOCH,
};

use sage_core::error::{AppError, AppResult};

use sage_domain::{editor::TextFile, resource::ResourceRef};

#[cfg(windows)]
pub mod atomic_write_windows;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub mod checked_write;
pub mod dir_cache;
pub mod directory_skip;
pub mod file_create;
pub mod file_rename;
pub mod file_walk;
mod git_resource;
mod identity;
pub mod ignore_rules;
mod listing;
pub(crate) mod name_order;
pub mod path_glob;
pub mod path_index;
pub mod resource_trash;
mod root_open;
pub mod search;
mod text_encoding;
mod text_read;
pub use listing::{ListDirectoryOptions, MAX_DIRECTORY_ENTRIES};
pub use text_encoding::{decode_text, decode_text_slice, encode_text, without_bom};
pub(crate) use text_read::{MAX_TEXT_FILE_BYTES, read_text_bytes_bounded};
pub use text_read::{content_fingerprint, decode_text_bytes, open_workspace_text_file};

#[cfg(windows)]
pub use identity::root_identity_file;
#[cfg(unix)]
pub use identity::root_identity_metadata;
pub use identity::{leaf_identity, root_identity_path};

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use file_create::platform::open_parent as open_held_parent;

/// Windows uses the rename walk: each handle denies delete sharing, so no
/// component can be renamed or removed, but shares write, so a file inside
/// the held directory can still be replaced. Returns the root first and the
/// parent last.
#[cfg(windows)]
pub fn open_held_parent(
    root: &Path,
    expected_root: RootIdentity,
    relative_path: &str,
) -> AppResult<Vec<fs::File>> {
    file_rename::platform::open_parent(file_rename::platform::ParentAuthority {
        root,
        expected_root,
        relative_path,
    })
}

const OUTSIDE_THE_PROJECT: &str = "This file is behind a link to a folder outside the project.";

/// The largest File the editor opens or saves (50 MiB, Zed/VS Code parity).
pub const MAX_EDITABLE_BYTES: u64 = 50 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Workspace {
    project_id: String,
    root_id: String,
    root: PathBuf,
    root_identity: RootIdentity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RootIdentity {
    volume: u64,
    file_id: [u8; 16],
}

impl RootIdentity {
    pub fn stable_bytes(self) -> [u8; 24] {
        let mut bytes = [0_u8; 24];
        bytes[..8].copy_from_slice(&self.volume.to_be_bytes());
        bytes[8..].copy_from_slice(&self.file_id);
        bytes
    }
}

impl Workspace {
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    pub fn root_id(&self) -> &str {
        &self.root_id
    }

    pub fn root_identity(&self) -> RootIdentity {
        self.root_identity
    }

    pub fn ensure_root_identity(&self) -> AppResult<()> {
        if root_identity_path(&self.root)? != self.root_identity {
            return Err(AppError::InvalidRequest(
                "workspace root identity changed before Git access".into(),
            ));
        }
        Ok(())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn resource(&self, relative_path: &str) -> AppResult<ResourceRef> {
        let resource = self.resource_unchecked(relative_path);
        let relative_path = self.validate_resource(&resource, false)?;
        Ok(self.resource_unchecked(&relative_path))
    }

    pub fn read_text_file(&self, resource: &ResourceRef) -> AppResult<TextFile> {
        let relative_path = self.validate_resource(resource, false)?;
        // Open through a held root before metadata/read. No later pathname is
        // reopened, closing final-link and parent/path replacement races.
        let mut file =
            open_workspace_text_file(&self.root, self.root_identity, &relative_path, None)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(AppError::InvalidRequest("resource is not a file".into()));
        }
        if metadata.len() > MAX_TEXT_FILE_BYTES {
            return Err(AppError::ResourceLimit(format!(
                "file exceeds the {} MiB text-view limit",
                MAX_TEXT_FILE_BYTES / 1024 / 1024
            )));
        }
        // Metadata is only early rejection; the same handle gets the bounded
        // +1 probe, so a growing source cannot evade admission.
        let bytes = read_text_bytes_bounded(&mut file)?;
        let (content, _) = decode_text(bytes)?;
        let line_ending = detect_line_ending(&content).into();
        let modified_at = metadata
            .modified()
            .ok()
            .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as u64);

        Ok(TextFile {
            resource: self.resource_unchecked(&relative_path),
            byte_len: content.len() as u64,
            content,
            line_ending,
            modified_at,
        })
    }

    pub fn validate_resource(&self, resource: &ResourceRef, allow_root: bool) -> AppResult<String> {
        if resource.root_id != self.root_id {
            return Err(AppError::InvalidRequest(
                "resource root does not match the resolved project root".into(),
            ));
        }
        validate_relative_path(&resource.relative_path, allow_root)?;
        let resolved = self.resolve_existing(&resource.relative_path, allow_root)?;
        let canonical = canonical_contract_relative(&self.root, &resolved)?;
        if canonical != resource.relative_path {
            return Err(AppError::InvalidRequest(
                "this path leads to another one, such as through a link, and Sage only opens or changes the file itself".into(),
            ));
        }
        Ok(canonical)
    }

    pub fn canonical_resource_identity(
        &self,
        resource: &ResourceRef,
        allow_root: bool,
    ) -> AppResult<ResourceRef> {
        if resource.root_id != self.root_id {
            return Err(AppError::InvalidRequest(
                "resource root does not match the resolved project root".into(),
            ));
        }
        validate_relative_path(&resource.relative_path, allow_root)?;
        let resolved = self.resolve_existing(&resource.relative_path, allow_root)?;
        let canonical = canonical_contract_relative(&self.root, &resolved)?;
        validate_relative_path(&canonical, allow_root)?;
        Ok(self.resource_unchecked(&canonical))
    }

    pub fn resolve_existing_file(&self, relative_path: &str) -> AppResult<PathBuf> {
        self.resolve_existing(relative_path, false)
    }

    fn resolve_existing(&self, relative_path: &str, allow_root: bool) -> AppResult<PathBuf> {
        validate_relative_path(relative_path, allow_root)?;

        let relative = Path::new(relative_path);
        let resolved = self.root.join(relative).canonicalize()?;
        if !resolved.starts_with(&self.root) {
            return Err(AppError::InvalidRequest(OUTSIDE_THE_PROJECT.into()));
        }
        Ok(resolved)
    }

    fn resource_unchecked(&self, relative_path: &str) -> ResourceRef {
        ResourceRef {
            root_id: self.root_id.clone(),
            relative_path: relative_path.into(),
        }
    }
}

fn validate_relative_path(relative_path: &str, allow_root: bool) -> AppResult<()> {
    if relative_path.is_empty() {
        return if allow_root {
            Ok(())
        } else {
            Err(AppError::InvalidRequest(
                "file path must not be empty".into(),
            ))
        };
    }
    if relative_path.contains('\\')
        || relative_path.starts_with('/')
        || relative_path.ends_with('/')
        || relative_path
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return Err(AppError::InvalidRequest(
            "path must use one canonical root-relative spelling".into(),
        ));
    }
    let relative = Path::new(relative_path);
    if relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(AppError::InvalidRequest(
            "path must stay within the workspace".into(),
        ));
    }
    Ok(())
}

pub fn validate_contract_path(relative_path: &str, allow_root: bool) -> AppResult<()> {
    validate_relative_path(relative_path, allow_root)
}

fn skip_not_found<T>(result: std::io::Result<T>) -> AppResult<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn entry_kind(ft: fs::FileType) -> &'static str {
    match (ft.is_dir(), ft.is_file(), ft.is_symlink()) {
        (true, _, _) => "directory",
        (_, true, _) => "file",
        (_, _, true) => "symlink",
        _ => "other",
    }
}

pub(crate) fn entry_rank(kind: &str) -> u8 {
    match kind {
        "directory" => 0,
        "file" => 1,
        "symlink" => 2,
        _ => 3,
    }
}

fn join_contract_path(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.into()
    } else {
        format!("{parent}/{name}")
    }
}

fn canonical_contract_relative(root: &Path, resolved: &Path) -> AppResult<String> {
    let relative = resolved
        .strip_prefix(root)
        .map_err(|_| AppError::InvalidRequest(OUTSIDE_THE_PROJECT.into()))?;
    relative
        .components()
        .map(|component| match component {
            Component::Normal(value) => value.to_str().map(str::to_owned).ok_or_else(|| {
                AppError::InvalidRequest("resource path is not valid Unicode".into())
            }),
            _ => Err(AppError::InvalidRequest(
                "resolved path is not root-relative".into(),
            )),
        })
        .collect::<AppResult<Vec<_>>>()
        .map(|parts| parts.join("/"))
}

pub fn detect_line_ending(content: &str) -> &'static str {
    let newlines = content.matches('\n').count();
    match content.matches("\r\n").count() {
        0 if newlines == 0 => "none",
        0 => "lf",
        crlf if crlf == newlines => "crlf",
        _ => "mixed",
    }
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
