use std::ffi::OsString;
use std::path::PathBuf;

use super::super::manifest::ManifestGuard;
use super::super::supervisor::{BatchScriptResolver, BoundedEnvironment, BoundedOsArgs};
use super::artifact::VerifiedArtifact;
use sage_process::error::LaunchError;

/// Every npm shim for the package names its folder; the rest of the shim
/// is npm's template, which changes between npm releases.
const CODEX_PACKAGE_DIRECTORY: &str = r"\node_modules\@openai\codex\";
const MAX_LAUNCHER_BYTES: u64 = 16 * 1024;

pub(super) struct BatchLaunchPlan {
    pub(super) node: PathBuf,
    pub(super) args: Vec<OsString>,
}

pub(super) fn parse_npm_codex_launcher(
    artifact: &VerifiedArtifact,
    manifest: Option<&ManifestGuard>,
    environment: &BoundedEnvironment,
    fixed_args: &BoundedOsArgs,
    batch_script: Option<BatchScriptResolver>,
) -> Result<BatchLaunchPlan, LaunchError> {
    let contents = artifact.read_launcher_bytes(MAX_LAUNCHER_BYTES)?;
    if !observed_npm_codex_launcher(&contents) {
        return Err(LaunchError::IdentityMismatch);
    }
    let launcher_directory = artifact
        .canonical_path
        .parent()
        .ok_or(LaunchError::InvalidAbsolutePath)?;
    let manifest = manifest.ok_or(LaunchError::IdentityMismatch)?;
    let contents =
        serde_json::from_slice(manifest.bytes()).map_err(|_| LaunchError::IdentityMismatch)?;
    let script = batch_script
        .and_then(|resolve| resolve(launcher_directory, &contents))
        .ok_or(LaunchError::IdentityMismatch)?;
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
    args.push(script.into_os_string());
    args.extend(fixed_args.as_slice().iter().cloned());
    Ok(BatchLaunchPlan { node, args })
}

#[cfg(feature = "test-support")]
pub fn batch_launch_plan_for_test(
    spec: &super::super::supervisor::LaunchSpec,
) -> Result<(PathBuf, Vec<OsString>), LaunchError> {
    let (artifact, guard) = VerifiedArtifact::open_with_manifest(spec)?;
    parse_npm_codex_launcher(
        &artifact,
        guard.as_ref(),
        &spec.environment,
        &spec.fixed_args,
        spec.artifact.batch_script,
    )
    .map(|plan| (plan.node, plan.args))
}

/// Whether the shim is npm's launcher for the Codex package, whatever
/// template the installing npm release used. Sage never runs the shim.
fn observed_npm_codex_launcher(contents: &[u8]) -> bool {
    std::str::from_utf8(contents).is_ok_and(|contents| {
        contents
            .to_ascii_lowercase()
            .contains(&CODEX_PACKAGE_DIRECTORY.to_ascii_lowercase())
    })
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
