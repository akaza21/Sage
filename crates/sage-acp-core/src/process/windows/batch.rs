use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::super::supervisor::{BoundedEnvironment, BoundedOsArgs};
use super::artifact::VerifiedArtifact;
use sage_process::error::LaunchError;

pub(super) struct BatchLaunchPlan {
    pub(super) node: PathBuf,
    pub(super) args: Vec<OsString>,
}

/// Starts Node with the script that the launcher names, without `cmd.exe`.
pub(super) fn node_launch_plan(
    artifact: &VerifiedArtifact,
    script: &Path,
    environment: &BoundedEnvironment,
    fixed_args: &BoundedOsArgs,
) -> Result<BatchLaunchPlan, LaunchError> {
    let launcher_directory = artifact
        .canonical_path
        .parent()
        .ok_or(LaunchError::InvalidAbsolutePath)?;
    let adjacent_node = launcher_directory.join("node.exe");
    let node = if adjacent_node.is_file() {
        adjacent_node
    } else {
        let path = environment
            .as_slice()
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("PATH"))
            .map(|(_, value)| value)
            .ok_or(LaunchError::IdentityMismatch)?;
        node_from_path(path)?
    };
    let mut args = Vec::with_capacity(fixed_args.as_slice().len().saturating_add(1));
    // Launch rewrites the verbatim script path to its ordinary spelling.
    args.push(script.as_os_str().to_owned());
    args.extend(fixed_args.as_slice().iter().cloned());
    Ok(BatchLaunchPlan { node, args })
}

fn node_from_path(path: &std::ffi::OsStr) -> Result<PathBuf, LaunchError> {
    path.to_string_lossy()
        .split(';')
        .filter(|directory| !directory.is_empty())
        .map(PathBuf::from)
        .map(|directory| directory.join("node.exe"))
        .find(|node| node.is_file())
        .ok_or(LaunchError::IdentityMismatch)
}
