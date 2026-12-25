use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{
    ProbeLimits,
    claude::{
        cached_sha256_file, discover_node_matching, node_candidates, npm_global_roots, read_json,
        required_package_text,
    },
    npm_package::shim_target,
    validation::authentic_descendant_file,
};

const PI_PACKAGES: [&str; 2] = [
    crate::harness_discovery::PI_PACKAGE,
    crate::harness_discovery::PI_LEGACY_PACKAGE,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredPiLaunch {
    pub entrypoint_path: PathBuf,
    pub package_version: String,
    pub node_engine: String,
    pub node_path: PathBuf,
    pub node_version: String,
    pub entrypoint_sha256: String,
    pub node_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PiLaunchDiscovery {
    Absent,
    PackageUnreadable,
    NodeAbsent,
    NodeVersionUnreadable,
    Present(Box<DiscoveredPiLaunch>),
}

#[cfg(any(test, feature = "test-support"))]
pub fn discover_pi_launch() -> PiLaunchDiscovery {
    discover_pi_launch_near(None)
}

pub fn discover_pi_launch_near(executable: Option<&Path>) -> PiLaunchDiscovery {
    let mut roots = Vec::new();
    if let Some(executable) = executable
        && let Some(parent) = executable.parent()
    {
        roots.push(parent.to_path_buf());
        if let Some(prefix) = parent.parent() {
            roots.push(prefix.join("lib"));
        }
        roots.push(parent.join("global").join("5"));
        if let Some(target) = shim_target(executable).or_else(|| executable.canonicalize().ok()) {
            roots.extend(
                target
                    .ancestors()
                    .filter(|folder| folder.join("node_modules").is_dir())
                    .map(Path::to_path_buf),
            );
        }
    }
    for root in npm_global_roots() {
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    discover_pi_launch_from(roots, node_candidates(), ProbeLimits::PRODUCTION)
}

fn package_relative(package: &str, name: impl AsRef<Path>) -> PathBuf {
    Path::new("node_modules").join(package).join(name)
}

pub(crate) fn discover_pi_launch_from(
    npm_roots: Vec<PathBuf>,
    node_paths: Vec<PathBuf>,
    limits: ProbeLimits,
) -> PiLaunchDiscovery {
    let found = npm_roots.into_iter().find_map(|root| {
        let canonical = root.canonicalize().ok().unwrap_or(root);
        PI_PACKAGES.into_iter().find_map(|pkg| {
            authentic_descendant_file(&canonical, package_relative(pkg, "package.json"))
                .then_some((canonical.clone(), pkg))
        })
    });
    let Some((npm_root, package_name)) = found else {
        return PiLaunchDiscovery::Absent;
    };
    let Some(package) = read_package(&npm_root, package_name) else {
        return PiLaunchDiscovery::PackageUnreadable;
    };
    let bundled = npm_root.join(if cfg!(windows) { "node.exe" } else { "node" });
    let mut candidates = vec![bundled];
    candidates.extend(node_paths);
    let node_engine = package.node_engine.clone();
    let Some((node_path, node_version)) =
        discover_node_matching(candidates.clone(), limits, |version| {
            crate::node_engine::parse_node_version(version)
                .and_then(|parsed| crate::node_engine::satisfies(&node_engine, parsed))
                .unwrap_or(false)
        })
    else {
        return if candidates.iter().any(|path| path.is_file()) {
            PiLaunchDiscovery::NodeVersionUnreadable
        } else {
            PiLaunchDiscovery::NodeAbsent
        };
    };
    let entrypoint_path = npm_root.join(package_relative(package_name, &package.entry));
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

fn read_package(npm_root: &Path, package_name: &str) -> Option<PiPackage> {
    let manifest = read_json(&npm_root.join(package_relative(package_name, "package.json")))?;
    let name = manifest.get("name").and_then(Value::as_str)?;
    if name != package_name {
        return None;
    }
    let entry = super::npm_package::bin_entry(&manifest, "pi")?;
    if !authentic_descendant_file(npm_root, package_relative(package_name, &entry)) {
        return None;
    }
    let engine = manifest
        .get("engines")
        .and_then(|engines| engines.get("node"))
        .and_then(Value::as_str)
        .filter(|engine| {
            !engine.is_empty() && engine.len() <= crate::node_engine::RANGE_BYTES_MAX
        })?;
    Some(PiPackage {
        version: required_package_text(&manifest, "version")?,
        node_engine: engine.to_owned(),
        entry,
    })
}
