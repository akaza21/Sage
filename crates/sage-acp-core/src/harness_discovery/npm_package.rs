use std::path::{Path, PathBuf};

use serde_json::Value;

#[cfg(any(test, feature = "test-support"))]
use super::claude::read_json;
#[cfg(any(windows, test, feature = "test-support"))]
use super::validation::authentic_descendant_file;

pub(crate) const BIN_ENTRY_BYTES_MAX: usize = 256;

#[cfg(any(test, feature = "test-support"))]
pub fn npm_package_bin(npm_root: &Path, package: &str, name: &str) -> Option<PathBuf> {
    let package_root = Path::new("node_modules").join(package);
    let manifest_relative = package_root.join("package.json");
    if !authentic_descendant_file(npm_root, &manifest_relative) {
        return None;
    }
    let manifest = read_json(&npm_root.join(manifest_relative))?;
    npm_package_bin_from_manifest(npm_root, package, name, &manifest)
}

#[cfg(any(windows, test, feature = "test-support"))]
pub fn npm_package_bin_from_manifest(
    npm_root: &Path,
    package: &str,
    name: &str,
    manifest: &Value,
) -> Option<PathBuf> {
    let package_root = Path::new("node_modules").join(package);
    if !authentic_descendant_file(npm_root, package_root.join("package.json")) {
        return None;
    }
    if manifest.get("name").and_then(Value::as_str) != Some(package) {
        return None;
    }
    let entry = package_root.join(bin_entry(manifest, name)?);
    authentic_descendant_file(npm_root, &entry).then(|| npm_root.join(entry))
}

pub(crate) fn bin_entry(manifest: &Value, name: &str) -> Option<PathBuf> {
    let bin = manifest.get("bin")?;
    let target = match bin {
        Value::String(target) => {
            let package = manifest.get("name").and_then(Value::as_str)?;
            let unscoped = package.rsplit('/').next().unwrap_or(package);
            (unscoped == name).then_some(target.as_str())?
        }
        _ => bin.get(name).and_then(Value::as_str)?,
    };
    relative_module(target)
}

fn relative_module(bin: &str) -> Option<PathBuf> {
    let relative = bin.strip_prefix("./").unwrap_or(bin);
    if relative.is_empty() || relative.len() > BIN_ENTRY_BYTES_MAX {
        return None;
    }
    let plain = relative.split('/').all(|component| {
        !matches!(component, "" | "." | "..")
            && component
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    });
    let path = Path::new(relative);
    let module = matches!(
        path.extension().and_then(std::ffi::OsStr::to_str),
        Some("js" | "mjs" | "cjs")
    );
    (plain && module).then(|| path.to_path_buf())
}
