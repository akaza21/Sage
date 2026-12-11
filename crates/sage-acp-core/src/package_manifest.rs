use std::{fs::File, path::Path};

use serde_json::Value;

use sage_acp_protocol::declared_test::DeclaredTestCommands;
use sage_core::limits::PREVIEW_LIMITS;

const MAX_MANIFEST_BYTES: u64 = PREVIEW_LIMITS.manifest_bytes;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageManifestError {
    Open,
    Metadata,
    Read,
    Malformed,
}

pub fn read_bounded_package_manifest(path: &Path) -> Result<Option<Value>, PackageManifestError> {
    if is_reparse_point(path)? {
        return Ok(None);
    }
    let file = File::open(path).map_err(|_| PackageManifestError::Open)?;
    let metadata = file
        .metadata()
        .map_err(|_| PackageManifestError::Metadata)?;
    if metadata.len() > MAX_MANIFEST_BYTES {
        return Ok(None);
    }
    let Some(bytes) = sage_core::bounded_read::read_capped(file, MAX_MANIFEST_BYTES)
        .map_err(|_| PackageManifestError::Read)?
    else {
        return Ok(None);
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| PackageManifestError::Malformed)
}

pub fn declared_test_commands_for_project(root: &Path) -> DeclaredTestCommands {
    let manifest = root.join("package.json");
    let Ok(Some(value)) = read_bounded_package_manifest(&manifest) else {
        return DeclaredTestCommands::default();
    };
    DeclaredTestCommands::from_manifest(&value)
}

#[cfg(windows)]
fn is_reparse_point(path: &Path) -> Result<bool, PackageManifestError> {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    let metadata = path
        .symlink_metadata()
        .map_err(|_| PackageManifestError::Metadata)?;
    Ok(metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

#[cfg(not(windows))]
fn is_reparse_point(path: &Path) -> Result<bool, PackageManifestError> {
    path.symlink_metadata()
        .map(|metadata| metadata.file_type().is_symlink())
        .map_err(|_| PackageManifestError::Metadata)
}
