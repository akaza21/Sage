//! Managed LSP binary directory layout, versioned receipts, and PATH resolution helpers.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::catalog::{ServerId, spec_for};
use crate::error::Result;

pub(crate) const ACTIVE_RECEIPT_FILE: &str = "active-receipt.json";
pub(crate) const VERSION_RECEIPT_FILE: &str = "receipt.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct InstallReceipt {
    pub server_id: String,
    pub platform: String,
    pub version_key: String,
    pub archive_sha256: String,
    pub binary_sha256: String,
    pub binary_bytes: u64,
    pub binary_name: String,
}

pub(crate) fn platform_tag() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

pub(crate) fn version_key_for_sha256(sha256: &str) -> String {
    let key: String = sha256
        .chars()
        .filter(char::is_ascii_hexdigit)
        .take(16)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if key.is_empty() {
        "unversioned".to_owned()
    } else {
        key
    }
}

fn safe_segment(value: &str) -> bool {
    !value.is_empty() && value != "." && value != ".." && !value.contains(['/', '\\', '\0', ':'])
}

pub(crate) fn final_bin_name(binary_name: &str) -> String {
    #[cfg(windows)]
    {
        if binary_name.ends_with(".exe") {
            binary_name.to_owned()
        } else {
            format!("{binary_name}.exe")
        }
    }
    #[cfg(not(windows))]
    {
        binary_name.to_owned()
    }
}

#[derive(Debug, Clone)]
pub struct LspPaths {
    root: PathBuf,
}

impl LspPaths {
    pub fn new(profile_or_app_data: impl AsRef<Path>) -> Self {
        Self {
            root: profile_or_app_data.as_ref().join("lsp"),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn server_dir(&self, id: ServerId) -> PathBuf {
        self.root.join(id.id())
    }

    pub fn temp_dir(&self) -> PathBuf {
        self.root.join("tmp")
    }

    pub fn versioned_server_dir(&self, id: ServerId, platform: &str, version: &str) -> PathBuf {
        self.server_dir(id)
            .join("versions")
            .join(platform)
            .join(version)
    }

    pub fn managed_binary_path(&self, id: ServerId) -> PathBuf {
        let exe = executable_names(spec_for(id).binary_name)
            .into_iter()
            .next()
            .unwrap_or_else(|| spec_for(id).binary_name.to_owned());
        self.server_dir(id).join(exe)
    }

    pub fn managed_binary_candidates(&self, id: ServerId) -> Vec<PathBuf> {
        let spec = spec_for(id);
        let dir = self.server_dir(id);
        let mut out = Vec::new();
        if let Some(versioned) = active_versioned_binary(self, id) {
            out.push(versioned);
        }
        for name in executable_names(spec.binary_name) {
            out.push(dir.join(&name));
            out.push(dir.join("bin").join(&name));
            out.push(dir.join("node_modules").join(".bin").join(&name));
        }
        out
    }
}

/// Returns the active verified versioned binary for `id`, if an `active-receipt.json`
/// exists and points to a safe, existing file inside `paths.server_dir(id)`.
pub(crate) fn active_versioned_binary(paths: &LspPaths, id: ServerId) -> Option<PathBuf> {
    let bytes = fs::read(paths.server_dir(id).join(ACTIVE_RECEIPT_FILE)).ok()?;
    let receipt: InstallReceipt = serde_json::from_slice(&bytes).ok()?;
    if receipt.server_id != id.id()
        || !safe_segment(&receipt.platform)
        || !safe_segment(&receipt.version_key)
        || !safe_segment(&receipt.binary_name)
    {
        return None;
    }
    let path = paths
        .versioned_server_dir(id, &receipt.platform, &receipt.version_key)
        .join(&receipt.binary_name);
    path.is_file().then_some(path)
}

pub(crate) fn write_active_receipt(
    paths: &LspPaths,
    id: ServerId,
    receipt: &InstallReceipt,
) -> Result<()> {
    let encoded = serde_json::to_vec_pretty(receipt)?;
    let tmp = paths
        .server_dir(id)
        .join(format!("{ACTIVE_RECEIPT_FILE}.{}.tmp", std::process::id()));
    let dst = paths.server_dir(id).join(ACTIVE_RECEIPT_FILE);
    fs::write(&tmp, encoded)?;
    let _ = fs::remove_file(&dst);
    fs::rename(&tmp, &dst)?;
    Ok(())
}

pub(crate) fn prune_stale_versions(
    paths: &LspPaths,
    id: ServerId,
    platform: &str,
    keep_version: &str,
) {
    let plat_dir = paths.server_dir(id).join("versions").join(platform);
    let Ok(entries) = fs::read_dir(plat_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_str() != Some(keep_version) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

pub fn resolve_binary(
    id: ServerId,
    paths: Option<&LspPaths>,
    custom_path: Option<&Path>,
) -> Option<PathBuf> {
    resolve_binary_with_path_env(id, paths, custom_path, std::env::var_os("PATH").as_deref())
}

pub fn resolve_binary_with_path_env(
    id: ServerId,
    paths: Option<&LspPaths>,
    custom_path: Option<&Path>,
    path_env: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    if let Some(custom) = custom_path
        && custom.is_file()
    {
        return Some(custom.to_path_buf());
    }
    if let Some(paths) = paths {
        for candidate in paths.managed_binary_candidates(id) {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let path_env = path_env?;
    let names = executable_names(spec_for(id).binary_name);
    for dir in std::env::split_paths(path_env) {
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn executable_names(base: &str) -> Vec<String> {
    #[cfg(windows)]
    {
        if base.ends_with(".exe") || base.ends_with(".cmd") || base.ends_with(".bat") {
            vec![base.to_owned()]
        } else {
            vec![
                format!("{base}.exe"),
                format!("{base}.cmd"),
                base.to_owned(),
            ]
        }
    }
    #[cfg(not(windows))]
    {
        vec![base.to_owned()]
    }
}
