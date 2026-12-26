use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use super::artifact::VerifiedArtifact;
use crate::process::supervisor::LaunchSpec;
use sage_process::error::LaunchError;

/// Starts Node with the script that the launcher names, without `cmd.exe`.
pub(super) fn node_launch_plan(
    launcher: &VerifiedArtifact,
    spec: &LaunchSpec,
) -> Result<(PathBuf, Vec<OsString>), LaunchError> {
    let script = spec
        .artifact
        .batch_script
        .as_deref()
        .ok_or(LaunchError::IdentityMismatch)?;
    let adjacent = launcher
        .canonical_path
        .parent()
        .ok_or(LaunchError::InvalidAbsolutePath)?;
    let path = spec
        .environment
        .as_slice()
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("PATH"))
        .map(|(_, value)| value.to_string_lossy())
        .unwrap_or_default();
    let node = std::iter::once(adjacent)
        .chain(
            path.split(';')
                .filter(|folder| !folder.is_empty())
                .map(Path::new),
        )
        .map(|folder| folder.join("node.exe"))
        .find(|node| node.is_file())
        .ok_or(LaunchError::IdentityMismatch)?;
    // Launch rewrites the verbatim script path to its ordinary spelling.
    let args = std::iter::once(script.into())
        .chain(spec.fixed_args.as_slice().iter().cloned())
        .collect();
    Ok((node, args))
}
