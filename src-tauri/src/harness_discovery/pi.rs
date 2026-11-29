use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{
    ProbeLimits,
    claude::{
        cached_sha256_file, discover_node_from, node_candidates, npm_global_roots, read_json,
        required_package_text,
    },
    validation::authentic_descendant_file,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DiscoveredPiLaunch {
    pub(crate) entrypoint_path: PathBuf,
    pub(crate) package_version: String,
    pub(crate) node_engine: String,
    pub(crate) node_path: PathBuf,
    pub(crate) node_version: String,
    pub(crate) entrypoint_sha256: String,
    pub(crate) node_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PiLaunchDiscovery {
    Absent,
    PackageUnreadable,
    NodeAbsent,
    NodeVersionUnreadable,
    Present(Box<DiscoveredPiLaunch>),
}

#[cfg(test)]
pub(crate) fn discover_pi_launch() -> PiLaunchDiscovery {
    discover_pi_launch_near(None)
}

pub(crate) fn discover_pi_launch_near(executable: Option<&Path>) -> PiLaunchDiscovery {
    let mut roots = Vec::new();
    if let Some(executable) = executable
        && let Some(parent) = executable.parent()
    {
        roots.push(parent.to_path_buf());
        if let Some(prefix) = parent.parent() {
            roots.push(prefix.join("lib"));
        }
    }
    for root in npm_global_roots() {
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    discover_pi_launch_from(roots, node_candidates(), ProbeLimits::PRODUCTION)
}

fn package_relative(name: impl AsRef<Path>) -> PathBuf {
    Path::new("node_modules")
        .join(crate::acp::bindings::pi::PI_PACKAGE)
        .join(name)
}

pub(super) fn discover_pi_launch_from(
    npm_roots: Vec<PathBuf>,
    node_paths: Vec<PathBuf>,
    limits: ProbeLimits,
) -> PiLaunchDiscovery {
    let Some(npm_root) = npm_roots
        .into_iter()
        .find(|root| authentic_descendant_file(root, package_relative("package.json")))
    else {
        return PiLaunchDiscovery::Absent;
    };
    let Some(package) = read_package(&npm_root) else {
        return PiLaunchDiscovery::PackageUnreadable;
    };
    // npm can install a private Node beside the shim; prefer it, then PATH.
    let bundled = npm_root.join(if cfg!(windows) { "node.exe" } else { "node" });
    let mut candidates = vec![bundled];
    candidates.extend(node_paths);
    let Some((node_path, node_version)) = discover_node_from(candidates.clone(), limits) else {
        return if candidates.iter().any(|path| path.is_file()) {
            PiLaunchDiscovery::NodeVersionUnreadable
        } else {
            PiLaunchDiscovery::NodeAbsent
        };
    };
    let entrypoint_path = npm_root.join(package_relative(&package.entry));
    let Some(entrypoint_sha256) = cached_sha256_file(&entrypoint_path) else {
        return PiLaunchDiscovery::PackageUnreadable;
    };
    let Some(node_sha256) = cached_sha256_file(&node_path) else {
        return PiLaunchDiscovery::NodeVersionUnreadable;
    };
    PiLaunchDiscovery::Present(Box::new(DiscoveredPiLaunch {
        entrypoint_path,
        package_version: package.version,
        node_engine: package.node_engine,
        node_path,
        node_version,
        entrypoint_sha256,
        node_sha256,
    }))
}

struct PiPackage {
    version: String,
    node_engine: String,
    entry: PathBuf,
}

fn read_package(npm_root: &Path) -> Option<PiPackage> {
    let manifest = read_json(&npm_root.join(package_relative("package.json")))?;
    let name = manifest.get("name").and_then(Value::as_str)?;
    if name != crate::acp::bindings::pi::PI_PACKAGE {
        return None;
    }
    let entry = super::npm_package::bin_entry(&manifest, "pi")?;
    if !authentic_descendant_file(npm_root, package_relative(&entry)) {
        return None;
    }
    let engine = manifest
        .get("engines")
        .and_then(|engines| engines.get("node"))
        .and_then(Value::as_str)
        .filter(|engine| {
            !engine.is_empty() && engine.len() <= crate::acp::bindings::node_engine::RANGE_BYTES_MAX
        })?;
    Some(PiPackage {
        version: required_package_text(&manifest, "version")?,
        node_engine: engine.to_owned(),
        entry,
    })
}

#[cfg(test)]
#[path = "pi_tests.rs"]
mod tests;
